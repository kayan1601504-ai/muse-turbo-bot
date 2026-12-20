// MUSE TURBO BOT — Telegram control panel for muse.ai (Muse / Hatch) accounts
// Single-file Rust, hosted_kit (ureq + serde_json). No external runtime deps.

use hosted_kit::{serde_json, ureq};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MUSE: &str = "https://muse.ai";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36";
const DEFAULT_DELAY_MS: u64 = 4000;

// ---------------------------------------------------------------- helpers

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn uuid4() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7);
    let mut s = nanos ^ 0x9E37_79B9_7F4A_7C15 ^ ((&nanos as *const u64 as u64) << 7);
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    let a = next();
    let b = next();
    let mut v = [0u8; 16];
    v[..8].copy_from_slice(&a.to_be_bytes());
    v[8..].copy_from_slice(&b.to_be_bytes());
    v[6] = (v[6] & 0x0f) | 0x40;
    v[8] = (v[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10], v[11], v[12], v[13], v[14], v[15]
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn trim_body(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        format!("{t}…")
    } else {
        t
    }
}

fn env_get(key: &str) -> Option<String> {
    if let Ok(v) = std::env::var(key) {
        let v = v.trim().to_string();
        if !v.is_empty() { return Some(v); }
    }
    let raw = fs::read_to_string("bot.env").ok()?;
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim() == key {
            let v = v.trim().trim_matches('"').trim_matches('\'').trim();
            if !v.is_empty() { return Some(v.to_string()); }
        }
    }
    None
}

fn data_dir() -> PathBuf {
    env_get("DATA_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("data"))
}

fn chunk_text(text: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for line in text.split_inclusive('\n') {
        if cur.chars().count() + line.chars().count() > limit && !cur.is_empty() {
            out.push(cur.clone());
            cur.clear();
        }
        if line.chars().count() > limit {
            for c in line.chars() {
                if cur.chars().count() >= limit {
                    out.push(cur.clone());
                    cur.clear();
                }
                cur.push(c);
            }
        } else {
            cur.push_str(line);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// ---------------------------------------------------------------- model

#[derive(Clone, Default)]
struct Account {
    email: String,
    cookies: BTreeMap<String, String>,
    created: i64,
    updated: i64,
    ok: bool,
    note: String,
}

#[derive(Clone, Default)]
struct Settings {
    delay_ms: u64,
    keepalive: bool,
}

impl Settings {
    fn sane(&mut self) {
        if self.delay_ms == 0 {
            self.delay_ms = DEFAULT_DELAY_MS;
        }
    }
}

#[derive(Clone, PartialEq)]
enum Step {
    Idle,
    AwaitEmail,
    AwaitOtp,
    AwaitCookie,
    AwaitCodes,
    AwaitWake,
}

#[derive(Clone, Default)]
struct Pending {
    email: String,
    region: String,
    csrf: String,
    cookies: BTreeMap<String, String>,
}

#[derive(Default)]
struct User {
    accounts: Vec<Account>,
    active: usize,
    step: Step,
    pending: Pending,
    settings: Settings,
}

impl Default for Step {
    fn default() -> Self {
        Step::Idle
    }
}

impl User {
    fn clone_user(&self) -> User {
        clone_user(self)
    }
    fn active_account(&self) -> Option<&Account> {
        self.accounts.get(self.active)
    }
    fn active_mut(&mut self) -> Option<&mut Account> {
        self.accounts.get_mut(self.active)
    }
}

struct App {
    owner: Option<i64>,
    users: BTreeMap<i64, User>,
    offset: i64,
}

impl App {
    fn user(&mut self, chat: i64) -> &mut User {
        self.users.entry(chat).or_insert_with(|| {
            let mut u = User::default();
            u.settings.delay_ms = DEFAULT_DELAY_MS;
            u.settings.keepalive = true;
            u
        })
    }
}

// ---------------------------------------------------------------- persistence

fn save_app(app: &App) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    let mut users = serde_json::Map::new();
    for (chat, u) in &app.users {
        let mut accounts = Vec::new();
        for a in &u.accounts {
            let mut ck = serde_json::Map::new();
            for (k, v) in &a.cookies {
                ck.insert(k.clone(), json!(v));
            }
            accounts.push(json!({
                "email": a.email,
                "cookies": Value::Object(ck),
                "created": a.created,
                "updated": a.updated,
                "ok": a.ok,
                "note": a.note,
            }));
        }
        users.insert(
            chat.to_string(),
            json!({
                "accounts": accounts,
                "active": u.active,
                "delay_ms": u.settings.delay_ms,
                "keepalive": u.settings.keepalive,
            }),
        );
    }
    let doc = json!({"owner": app.owner, "users": Value::Object(users)});
    let tmp = dir.join("state.json.tmp");
    if fs::write(&tmp, serde_json::to_vec_pretty(&doc).unwrap_or_default()).is_ok() {
        let _ = fs::rename(&tmp, dir.join("state.json"));
    }
}

fn load_app() -> App {
    let mut app = App { owner: env_get("OWNER_ID").and_then(|v| v.trim().parse().ok()), users: BTreeMap::new(), offset: 0 };
    let path = data_dir().join("state.json");
    let Ok(raw) = fs::read_to_string(&path) else { return app };
    let Ok(doc) = serde_json::from_str::<Value>(&raw) else { return app };
    if app.owner.is_none() {
        app.owner = doc.get("owner").and_then(|v| v.as_i64());
    }
    if let Some(users) = doc.get("users").and_then(|v| v.as_object()) {
        for (k, v) in users {
            let Ok(chat) = k.parse::<i64>() else { continue };
            let mut u = User::default();
            u.settings.delay_ms = v.get("delay_ms").and_then(|x| x.as_u64()).unwrap_or(DEFAULT_DELAY_MS);
            u.settings.sane();
            u.settings.keepalive = v.get("keepalive").and_then(|x| x.as_bool()).unwrap_or(true);
            u.active = v.get("active").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
            if let Some(arr) = v.get("accounts").and_then(|x| x.as_array()) {
                for a in arr {
                    let mut acc = Account::default();
                    acc.email = a.get("email").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    acc.created = a.get("created").and_then(|x| x.as_i64()).unwrap_or(0);
                    acc.updated = a.get("updated").and_then(|x| x.as_i64()).unwrap_or(0);
                    acc.ok = a.get("ok").and_then(|x| x.as_bool()).unwrap_or(false);
                    acc.note = a.get("note").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    if let Some(cs) = a.get("cookies").and_then(|x| x.as_object()) {
                        for (ck, cv) in cs {
                            if let Some(s) = cv.as_str() {
                                acc.cookies.insert(ck.clone(), s.to_string());
                            }
                        }
                    }
                    u.accounts.push(acc);
                }
            }
            if u.active >= u.accounts.len() {
                u.active = 0;
            }
            app.users.insert(chat, u);
        }
    }
    app
}

// ---------------------------------------------------------------- muse client

struct Muse {
    agent: ureq::Agent,
    cookies: BTreeMap<String, String>,
}

struct Resp {
    status: u16,
    body: String,
    json: Value,
}

impl Muse {
    fn new(cookies: BTreeMap<String, String>) -> Self {
        let mut cfg = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .user_agent(UA);
        if let Some(p) = env_get("MUSE_PROXY") {
            if !p.trim().is_empty() {
                if let Ok(proxy) = ureq::Proxy::new(p.trim()) {
                    cfg = cfg.proxy(Some(proxy));
                }
            }
        }
        Muse { agent: cfg.build().new_agent(), cookies }
    }

    fn from_cookie_string(raw: &str) -> Self {
        let mut map = BTreeMap::new();
        for part in raw.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((k, v)) = part.split_once('=') {
                let k = k.trim();
                if k.is_empty() || k.eq_ignore_ascii_case("path") || k.eq_ignore_ascii_case("domain") {
                    continue;
                }
                map.insert(k.to_string(), v.trim().to_string());
            }
        }
        Muse::new(map)
    }

    fn cookie_string(&self) -> String {
        self.cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn absorb(&mut self, resp: &ureq::http::Response<ureq::Body>) {
        for v in resp.headers().get_all("set-cookie") {
            let Ok(s) = v.to_str() else { continue };
            let mut live = true;
            for attr in s.split(';').skip(1) {
                let a = attr.trim().to_ascii_lowercase();
                if a.starts_with("max-age=0") || a == "max-age=-1" {
                    live = false;
                }
                if a.starts_with("expires=thu, 01 jan 1970") {
                    live = false;
                }
            }
            let pair = s.split(';').next().unwrap_or("");
            let Some((k, val)) = pair.split_once('=') else { continue };
            let k = k.trim();
            if k.is_empty() {
                continue;
            }
            if live && !val.is_empty() {
                self.cookies.insert(k.to_string(), val.to_string());
            } else {
                self.cookies.remove(k);
            }
        }
    }

    fn call(&mut self, method: &str, path: &str, body: Option<String>, csrf: Option<&str>, caa: Option<&str>) -> Resp {
        let url = format!("{MUSE}{path}");
        let ck = self.cookie_string();
        let wf = uuid4();
        macro_rules! hdrs {
            ($rb:expr) => {{
                let mut __rb = $rb
                    .header("Accept", "*/*")
                    .header("Accept-Language", "en-US,en;q=0.9")
                    .header("Cache-Control", "no-cache")
                    .header("Pragma", "no-cache")
                    .header("Origin", MUSE)
                    .header("Referer", "https://muse.ai/?aymh_complete=1")
                    .header("sec-ch-ua", "\"Not:A-Brand\";v=\"8\", \"Chromium\";v=\"156\"")
                    .header("sec-ch-ua-mobile", "?0")
                    .header("sec-ch-ua-platform", "\"Windows\"")
                    .header("sec-fetch-dest", "empty")
                    .header("sec-fetch-mode", "cors")
                    .header("sec-fetch-site", "same-origin")
                    .header("x-hatch-waterfall-id", wf.as_str());
                if method != "GET" {
                    __rb = __rb.header("Content-Type", "application/json");
                }
                if let Some(t) = csrf {
                    __rb = __rb.header("x-hatch-csrf-token", t);
                }
                if let Some(c) = caa {
                    __rb = __rb.header("x-hatch-caa-reg-entry-point", c);
                }
                if !ck.is_empty() {
                    __rb = __rb.header("Cookie", ck.as_str());
                }
                __rb
            }};
        }
        let out = if method == "GET" {
            hdrs!(self.agent.get(&url)).call()
        } else {
            hdrs!(self.agent.post(&url)).send(body.unwrap_or_default())
        };
        match out {
            Ok(mut r) => {
                let status = r.status().as_u16();
                self.absorb(&r);
                let body = r.body_mut().read_to_string().unwrap_or_default();
                let json = serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
                Resp { status, body, json }
            }
            Err(e) => Resp { status: 0, body: format!("{e}"), json: Value::Null },
        }
    }

    // ---- auth
    fn restart(&mut self) -> Resp {
        self.call("POST", "/api/auth/native/restart", Some("{}".into()), None, None)
    }

    fn send_otp(&mut self, email: &str, region: &str, csrf: &str) -> Resp {
        let body = json!({"contact_point": email, "region": region}).to_string();
        self.call("POST", "/api/auth/native/send-otp", Some(body), Some(csrf), Some("login_home"))
    }

    fn confirm_otp(&mut self, code: &str, csrf: &str) -> Resp {
        let body = json!({
            "otp_code": code,
            "remember_device": true,
            "supports_muse_link_transparency": true,
            "security_key_related_origins": true
        })
        .to_string();
        self.call("POST", "/api/auth/native/confirm-otp", Some(body), Some(csrf), Some("login_home"))
    }

    fn resend_otp(&mut self, csrf: &str) -> Resp {
        self.call("POST", "/api/auth/native/resend-otp", Some("{}".into()), Some(csrf), Some("login_home"))
    }

    // ---- hatch
    fn invite_info(&mut self) -> Resp {
        self.call("GET", "/api/hatch/invite", None, None, None)
    }
    fn create_invite(&mut self) -> Resp {
        self.call("POST", "/api/hatch/invite", Some("{}".into()), None, None)
    }
    fn feature_invites(&mut self) -> Resp {
        self.call("GET", "/api/hatch/feature-invites/mine", None, None, None)
    }
    fn redeem(&mut self, code: &str) -> Resp {
        let body = json!({"code": code, "supportsRedemptionStatus": true}).to_string();
        self.call("POST", "/api/hatch/invite-code/redeem", Some(body), None, None)
    }
    fn wake(&mut self, vm_id: &str, open_id: &str) -> Resp {
        let body = json!({
            "vm_id": vm_id,
            "retry_count": 0,
            "connect_attempt_id": uuid4(),
            "wake_trigger": "mount",
            "open_id": open_id,
            "away_ms": 0
        })
        .to_string();
        self.call("POST", "/api/hatch/vm/wake", Some(body), None, None)
    }
    fn promotion(&mut self, key: &str) -> Resp {
        let path = format!("/api/hatch/promotion-status?key={key}");
        self.call("POST", &path, Some("{}".into()), None, None)
    }
    fn stateful_sharing(&mut self) -> Resp {
        self.call("POST", "/api/hatch/stateful-sharing", Some("{}".into()), None, None)
    }
}

// ---------------------------------------------------------------- telegram

struct Bot {
    token: String,
    agent: ureq::Agent,
}

impl Bot {
    fn new(token: String) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(70)))
            .http_status_as_error(false)
            .build()
            .new_agent();
        Bot { token, agent }
    }

    fn call(&self, method: &str, body: Value) -> Value {
        let url = format!("https://api.telegram.org/bot{}/{method}", self.token);
        let text = body.to_string();
        match self.agent.post(&url).header("Content-Type", "application/json").send(text) {
            Ok(mut r) => r.body_mut().read_to_string().unwrap_or_default().trim().to_string().parse::<Value>().unwrap_or(json!({"ok": false})),
            Err(e) => json!({"ok": false, "error": format!("{e}")}),
        }
    }

    fn send<S: AsRef<str>>(&self, chat: i64, text: S) {
        for part in chunk_text(text.as_ref(), 3800) {
            let _ = self.call(
                "sendMessage",
                json!({"chat_id": chat, "text": part, "parse_mode": "HTML", "disable_web_page_preview": true}),
            );
        }
    }

    fn send_kb<S: AsRef<str>>(&self, chat: i64, text: S, kb: Value) {
        let text = text.as_ref();
        let r = self.call(
            "sendMessage",
            json!({"chat_id": chat, "text": text, "parse_mode": "HTML",
                   "disable_web_page_preview": true, "reply_markup": {"inline_keyboard": kb}}),
        );
        if r.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            // HTML parse fallback
            let _ = self.call(
                "sendMessage",
                json!({"chat_id": chat, "text": strip_tags(text), "disable_web_page_preview": true,
                       "reply_markup": {"inline_keyboard": kb}}),
            );
        }
    }

    fn answer(&self, id: &str, text: &str) {
        let _ = self.call("answerCallbackQuery", json!({"callback_query_id": id, "text": text, "show_alert": false}));
    }

    fn get_updates(&self, offset: i64) -> Vec<Value> {
        let r = self.call("getUpdates", json!({"offset": offset, "timeout": 25, "allowed_updates": ["message", "callback_query"]}));
        r.get("result").and_then(|v| v.as_array()).cloned().unwrap_or_default()
    }
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut inside = false;
    for c in s.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")
}

// ---------------------------------------------------------------- ui

fn menu_kb() -> Value {
    json!([
        [{"text": "➕ إضافة حساب (OTP)", "callback_data": "add"}, {"text": "🍪 استيراد كوكيز", "callback_data": "cookie"}],
        [{"text": "📊 حالة الحساب", "callback_data": "status"}, {"text": "🎟 توليد كود دعوة", "callback_data": "gen"}],
        [{"text": "📥 فك أكواد (دفعة)", "callback_data": "redeem"}, {"text": "💤 إيقاظ VM", "callback_data": "wake"}],
        [{"text": "👤 حساباتي", "callback_data": "accounts"}, {"text": "🔁 فحص الجلسات", "callback_data": "refresh"}],
        [{"text": "📤 تصدير الجلسة", "callback_data": "export"}, {"text": "⚙️ الإعدادات", "callback_data": "settings"}]
    ])
}

fn back_kb() -> Value {
    json!([[{"text": "⬅️ القائمة", "callback_data": "menu"}]])
}

fn menu_text(u: &User) -> String {
    let acc = match u.active_account() {
        Some(a) => {
            let st = if a.ok { "🟢 شغالة" } else { "🔴 محتاجة تسجيل دخول" };
            let upd = if a.updated > 0 {
                let mins = ((now() - a.updated).max(0)) / 60;
                format!("{mins} دقيقة")
            } else {
                "—".into()
            };
            format!("<b>{}</b>\nالجلسة: {st}\nآخر تحديث: {upd}", esc(&a.email))
        }
        None => "مفيش حساب متضاف لسه — ابدأ بـ «➕ إضافة حساب»".to_string(),
    };
    format!(
        "🎯 <b>MUSE TURBO BOT</b>\n\n{acc}\n\nعدد الحسابات: <b>{}</b>\nالتأخير بين الأكواد: <b>{} ث</b>\nفحص الجلسات تلقائي: <b>{}</b>\n\nاختار من تحت 👇",
        u.accounts.len(),
        u.settings.delay_ms / 1000,
        if u.settings.keepalive { "مفعّل ✅" } else { "متوقف ⛔" }
    )
}

fn help_text() -> String {
    "🧭 <b>طريقة الاستخدام</b>\n\n\
1) <b>➕ إضافة حساب</b> — تبعت إيميل حساب Muse، بيجيلك كود OTP على الإيميل، تبعته هنا وتخلص. الجلسة بتتخزن وبتفضل شغالة.\n\
2) <b>🍪 استيراد كوكيز</b> — لو عندك جلسة من المتصفح، الصق الكوكيز كلها مرة واحدة.\n\
3) <b>📊 حالة الحساب</b> — حالة الدعوات، الأكواد، الـVM، الـpromotions.\n\
4) <b>🎟 توليد كود</b> — يعمل كود دعوة جديد ويكتبه لك جاهز للنشر.\n\
5) <b>📥 فك أكواد</b> — تبعت الأكواد سطر أو مسافات، يفكهم واحد واحد ويديك تقرير.\n\
6) <b>💤 إيقاظ VM</b> — إرسال wake للـVM بتاع الحساب.\n\n\
الجلسة بتتجدد تلقائي كل شوية، ولو وقعت البوت يقولك."
        .to_string()
}

fn account_line(_i: usize, a: &Account, active: bool) -> String {
    format!(
        "{} <b>{}</b> — {}{}",
        if active { "✅" } else { "▫️" },
        esc(&a.email),
        if a.ok { "🟢" } else { "🔴" },
        if a.note.is_empty() { String::new() } else { format!("\n    <i>{}</i>", esc(&a.note)) }
    )
}

// ---------------------------------------------------------------- actions

fn account_status(bot: &Bot, chat: i64, u: &mut User) {
    let Some(acc) = u.active_account().cloned() else {
        bot.send_kb(chat, "مفيش حساب. أضف حساب الأول.", back_kb());
        return;
    };
    let mut m = Muse::new(acc.cookies.clone());
    let inv = m.invite_info();
    if inv.status == 401 {
        if let Some(a) = u.active_mut() {
            a.ok = false;
            a.note = "الجلسة انتهت — سجّل دخول تاني".into();
        }
        bot.send_kb(chat, format!("🔴 جلسة <b>{}</b> انتهت. اعمل تسجيل دخول جديد.", esc(&acc.email)), json!([[{"text": "➕ تسجيل دخول", "callback_data": "add"}], [{"text": "⬅️ القائمة", "callback_data": "menu"}]]));
        return;
    }

    let mut out = format!("📊 <b>حساب {}</b>\n\n", esc(&acc.email));
    if inv.status == 200 {
        let st = inv.json.get("invite_state").and_then(|v| v.as_str()).unwrap_or("—");
        let show_gift = inv.json.get("show_gift").and_then(|v| v.as_bool()).unwrap_or(false);
        out.push_str(&format!("• حالة الدعوة: <b>{}</b>\n", esc(st)));
        out.push_str(&format!("• هدية ظاهرة: {}\n", if show_gift { "نعم" } else { "لا" }));
        if let Some(c) = inv.json.get("code").and_then(|v| v.as_str()) {
            out.push_str(&format!("• الكود الحالي: <code>{}</code>\n", esc(c)));
        }
        if let Some(uu) = inv.json.get("use_count").and_then(|v| v.as_u64()) {
            let mx = inv.json.get("max_uses").and_then(|v| v.as_u64()).unwrap_or(0);
            out.push_str(&format!("• الاستخدام: {uu}/{mx}\n"));
        }
    } else {
        out.push_str(&format!("• الدعوة: خطأ {}\n", inv.status));
    }

    let fi = m.feature_invites();
    if fi.status == 200 {
        let can = fi.json.get("can_send_invites").and_then(|v| v.as_bool()).unwrap_or(false);
        let nda = fi.json.get("nda_signed").and_then(|v| v.as_bool()).unwrap_or(false);
        let n = fi.json.get("invites").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
        out.push_str(&format!("• دعوات الميزة: <b>{n}</b> · الإرسال متاح: {} · NDA: {}\n", if can { "✅" } else { "❌" }, if nda { "✅" } else { "❌" }));
        if let Some(arr) = fi.json.get("invites").and_then(|v| v.as_array()) {
            for it in arr.iter().take(5) {
                let s = serde_json::to_string(it).unwrap_or_default();
                out.push_str(&format!("    – {}\n", esc(&trim_body(&s, 90))));
            }
        }
    }

    let sh = m.stateful_sharing();
    if sh.status == 200 {
        let en = sh.json.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
        out.push_str(&format!("• stateful-sharing: {}\n", if en { "مفعّل" } else { "متوقف" }));
    }

    if let Some(a) = u.active_mut() {
        a.ok = true;
        a.note.clear();
        a.updated = now();
        a.cookies = m.cookies.clone();
    }
    bot.send_kb(chat, out, back_kb());
}

fn clone_user(u: &User) -> User {
    let mut n = User::default();
    n.accounts = u.accounts.clone();
    n.active = u.active;
    n.settings = u.settings.clone();
    n.step = Step::Idle;
    n.pending = Pending::default();
    n
}

// ---------------------------------------------------------------- main loop

fn allowed(app: &App, chat: i64) -> bool {
    match app.owner {
        Some(o) => o == chat,
        None => true,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // diagnostics: --restart  (bootstrap check)  |  --check "<cookie>"  (session check)
    if args.len() >= 2 && args[1] == "--restart" {
        let mut m = Muse::new(BTreeMap::new());
        let r = m.restart();
        println!("restart status={} flow_state={} csrf={}", r.status,
            r.json.get("flow_state").and_then(|v| v.as_str()).unwrap_or("-"),
            if m.cookies.contains_key("hatch_native_auth_csrf") { "yes" } else { "no" });
        return;
    }
    if args.len() >= 3 && args[1] == "--login-test" {
        let mut m = Muse::new(BTreeMap::new());
        let r0 = m.restart();
        let csrf = r0.json.get("csrf_token").and_then(|v| v.as_str()).unwrap_or("").to_string();
        println!("restart={} csrf_len={}", r0.status, csrf.len());
        let r = m.send_otp(&args[2], "US", &csrf);
        println!("send-otp status={} body={}", r.status, trim_body(&r.body, 300));
        return;
    }
    if args.len() >= 3 && args[1] == "--probe" {
        let mut m = Muse::from_cookie_string(&args[2]);
        let inv = m.invite_info();
        println!("invite: {} state={} gift={}", inv.status,
            inv.json.get("invite_state").and_then(|v| v.as_str()).unwrap_or("-"),
            inv.json.get("show_gift").and_then(|v| v.as_bool()).unwrap_or(false));
        let fi = m.feature_invites();
        println!("feature-invites: {} can_send={} nda={} n={}", fi.status,
            fi.json.get("can_send_invites").and_then(|v| v.as_bool()).unwrap_or(false),
            fi.json.get("nda_signed").and_then(|v| v.as_bool()).unwrap_or(false),
            fi.json.get("invites").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0));
        let sh = m.stateful_sharing();
        println!("stateful-sharing: {} enabled={}", sh.status,
            sh.json.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false));
        return;
    }
    if args.len() >= 3 && args[1] == "--check" {
        let mut m = Muse::from_cookie_string(&args[2]);
        let r = m.invite_info();
        println!("invite status={} body={}", r.status, trim_body(&r.body, 300));
        return;
    }

    let token = match env_get("BOT_TOKEN") {
        Some(t) => t,
        None => {
            eprintln!("BOT_TOKEN is required");
            std::process::exit(2);
        }
    };
    let _ = fs::create_dir_all(data_dir());
    let bot = Arc::new(Bot::new(token));
    let me = bot.call("getMe", json!({}));
    if me.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        eprintln!("bad token: {}", trim_body(&me.to_string(), 200));
        std::process::exit(3);
    }
    println!("bot online: @{}", me["result"]["username"].as_str().unwrap_or("?"));

    let app = Arc::new(Mutex::new(load_app()));
    spawn_keepalive(bot.clone(), app.clone());

    loop {
        let offset = { app.lock().unwrap().offset };
        let updates = bot.get_updates(offset);
        if updates.is_empty() {
            continue;
        }
        for upd in updates {
            let uid = upd.get("update_id").and_then(|v| v.as_i64()).unwrap_or(0);
            {
                let mut a = app.lock().unwrap();
                a.offset = uid + 1;
            }
            if let Some(cb) = upd.get("callback_query") {
                let chat = cb.pointer("/message/chat/id").and_then(|v| v.as_i64()).unwrap_or(0);
                let cid = cb.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let data = cb.get("data").and_then(|v| v.as_str()).unwrap_or("").to_string();
                handle_callback(&bot, &app, chat, &cid, &data);
            } else if let Some(msg) = upd.get("message") {
                let chat = msg.pointer("/chat/id").and_then(|v| v.as_i64()).unwrap_or(0);
                let text = msg.get("text").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                if chat == 0 || text.is_empty() {
                    continue;
                }
                handle_message(&bot, &app, chat, &text);
            }
        }
    }
}

fn spawn_keepalive(bot: Arc<Bot>, app: Arc<Mutex<App>>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1200));
        let snapshot: Vec<(i64, Vec<Account>, bool)> = {
            let a = app.lock().unwrap();
            a.users.iter().map(|(c, u)| (*c, u.accounts.clone(), u.settings.keepalive)).collect()
        };
        for (chat, accounts, keep) in snapshot {
            if !keep || accounts.is_empty() {
                continue;
            }
            for acc in accounts {
                let mut m = Muse::new(acc.cookies.clone());
                let r = m.invite_info();
                let ok = r.status == 200;
                let was_ok = acc.ok;
                {
                    let mut a = app.lock().unwrap();
                    if let Some(u) = a.users.get_mut(&chat) {
                        if let Some(x) = u.accounts.iter_mut().find(|x| x.email == acc.email) {
                            x.ok = ok;
                            x.updated = now();
                            if ok {
                                x.cookies = m.cookies.clone();
                                x.note.clear();
                            } else if r.status == 401 {
                                x.note = "الجلسة انتهت — تسجيل دخول جديد".into();
                            }
                        }
                    }
                    save_app(&a);
                }
                if was_ok && !ok {
                    bot.send(chat, &format!("⚠️ جلسة <b>{}</b> وقعت. محتاج تسجيل دخول جديد من القائمة.", esc(&acc.email)));
                }
            }
        }
    });
}

fn handle_callback(bot: &Arc<Bot>, app: &Arc<Mutex<App>>, chat: i64, cid: &str, data: &str) {
    if !allowed(&app.lock().unwrap(), chat) {
        bot.answer(cid, "البوت ده خاص.");
        return;
    }
    let mut guard = app.lock().unwrap();
    let mut u = guard.user(chat).clone_user();
    drop(guard);

    let reply: Option<(String, Value)> = match data {
        "menu" => Some((menu_text(&u), menu_kb())),
        "help" => Some((help_text(), back_kb())),
        "add" => {
            let mut m = Muse::new(BTreeMap::new());
            let r = m.restart();
            if r.status != 201 && r.status != 200 {
                Some((format!("⚠️ الخدمة ما ردتش صح ({}) حاول تاني.", r.status), back_kb()))
            } else {
                let csrf = r
                    .json
                    .get("csrf_token")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| m.cookies.get("hatch_native_auth_csrf").map(|v| v.split('.').next().unwrap_or("").to_string()))
                    .unwrap_or_default();
                u.step = Step::AwaitEmail;
                u.pending = Pending { email: String::new(), region: "US".into(), csrf, cookies: m.cookies.clone() };
                Some((
                    "📧 <b>ابعت إيميل حساب Muse.</b>\n\nمثال:\n<code>user@mail.com</code>\n\nولو عايز تحدد الـregion: <code>user@mail.com|EG</code>\n\n(/cancel للإلغاء)"
                        .to_string(),
                    back_kb(),
                ))
            }
        }
        "cookie" => {
            u.step = Step::AwaitCookie;
            Some((
                "🍪 <b>الصق الكوكيز</b> من المتصفح (بعد ما تكون داخل muse.ai):\n\n<code>hatch_sess=...; hatch_native_auth_temp=...; hatch_native_auth_device=...</code>\n\n\
تقدر تلصق الكوكي كله مرة واحدة. (/cancel للإلغاء)"
                    .to_string(),
                back_kb(),
            ))
        }
        "status" => {
            let mut guard = app.lock().unwrap();
            let mut user_now = guard.user(chat).clone_user();
            drop(guard);
            account_status(bot, chat, &mut user_now);
            u = user_now;
            None
        }
        "gen" => match u.active_account().cloned() {
            None => Some(("مفيش حساب. أضف حساب الأول.".to_string(), back_kb())),
            Some(acc) => {
            let mut m = Muse::new(acc.cookies.clone());
            let r = m.create_invite();
            if r.status == 200 {
                let code = r.json.get("code").and_then(|v| v.as_str()).unwrap_or("-").to_string();
                let max = r.json.get("max_uses").and_then(|v| v.as_u64()).unwrap_or(0);
                let used = r.json.get("use_count").and_then(|v| v.as_u64()).unwrap_or(0);
                let link = r.json.get("invite_link").and_then(|v| v.as_str()).unwrap_or("https://muse.ai/join");
                let share = r.json.get("share_text").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(a) = u.active_mut() {
                    a.cookies = m.cookies.clone();
                    a.ok = true;
                    a.updated = now();
                }
                let txt = format!(
                    "🎟 <b>كود الدعوة جاهز</b>\n\nالكود: <code>{}</code>\nالاستخدام: {used}/{max}\nاللينك: {}\n\n<i>{}</i>",
                    esc(&code), esc(link), esc(&share)
                );
                Some((txt, back_kb()))
            } else if r.status == 401 {
                Some(("🔴 الجلسة انتهت. سجّل دخول جديد.".to_string(), json!([[{"text": "➕ تسجيل دخول", "callback_data": "add"}]])))
            } else {
                Some((format!("⚠️ فشل توليد الكود ({})\n<code>{}</code>", r.status, esc(&trim_body(&r.body, 200))), back_kb()))
            }
            }
        },
        "redeem" => {
            if u.active_account().is_none() {
                Some(("مفيش حساب. أضف حساب الأول.".to_string(), back_kb()))
            } else {
                u.step = Step::AwaitCodes;
                Some((
                    "📥 <b>ابعت الأكواد</b> — سطر لكل كود أو مسافات بينهم.\n\nمثال:\n<code>6FQMQD\n63KY8H\nAB12CD</code>\n\nهفكهم واحد واحد بتأخير آمن بينهم. (/cancel للإلغاء)"
                        .to_string(),
                    back_kb(),
                ))
            }
        }
        "wake" => {
            u.step = Step::AwaitWake;
            Some((
                "💤 <b>إيقاظ VM</b>\n\nابعت: <code>vm_id open_id</code>\n\nمثال:\n<code>cbf32440-4656-4f16-9e80-440dce1ca21b d79fb3c7-4b5d-4bdc-9121-f9cfa74ae06a</code>\n\n(لو مش عارف الـids، ابعت <code>vm_id</code> بس وأنا أجرّب بالـopen_id الفاضي)"
                    .to_string(),
                back_kb(),
            ))
        }
        "accounts" => {
            if u.accounts.is_empty() {
                Some(("مفيش حسابات مضافة.".to_string(), back_kb()))
            } else {
                let mut txt = String::from("👤 <b>حساباتي</b>\n\n");
                let mut kb: Vec<Value> = Vec::new();
                for (i, a) in u.accounts.iter().enumerate() {
                    txt.push_str(&account_line(i, a, i == u.active));
                    txt.push('\n');
                    kb.push(json!([
                        {"text": format!("{} {}", if i == u.active { "✅" } else { "▫️" }, a.email.chars().take(18).collect::<String>()), "callback_data": format!("sw:{i}")},
                        {"text": "🗑", "callback_data": format!("del:{i}")}
                    ]));
                }
                kb.push(json!([{"text": "⬅️ القائمة", "callback_data": "menu"}]));
                Some((txt, Value::Array(kb)))
            }
        }
        "refresh" => {
            if u.accounts.is_empty() {
                Some(("مفيش حسابات.".to_string(), back_kb()))
            } else {
                let mut txt = String::from("🔁 <b>فحص الجلسات</b>\n\n");
                for i in 0..u.accounts.len() {
                    let cookies = u.accounts[i].cookies.clone();
                    let email = u.accounts[i].email.clone();
                    let mut m = Muse::new(cookies);
                    let r = m.invite_info();
                    let ok = r.status == 200;
                    u.accounts[i].ok = ok;
                    u.accounts[i].updated = now();
                    if ok {
                        u.accounts[i].cookies = m.cookies.clone();
                        u.accounts[i].note.clear();
                    } else if r.status == 401 {
                        u.accounts[i].note = "الجلسة انتهت".into();
                    }
                    txt.push_str(&format!("{} <b>{}</b> — {}\n", if ok { "🟢" } else { "🔴" }, esc(&email), if ok { "شغالة".to_string() } else { format!("خطأ {}", r.status) }));
                }
                Some((txt, back_kb()))
            }
        }
        "export" => match u.active_account().cloned() {
            None => Some(("مفيش حساب.".to_string(), back_kb())),
            Some(acc) => {
                let ck = acc.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
                Some((format!("📤 <b>جلسة {}</b>\n\n<code>{}</code>\n\nاحفظها في مكان آمن — دي تعادل تسجيل الدخول.", esc(&acc.email), esc(&ck)), back_kb()))
            }
        }
        "settings" => {
            let kb = json!([
                [{"text": format!("⏱ التأخير: {}ث", u.settings.delay_ms / 1000), "callback_data": "set:delay"}],
                [{"text": format!("فحص تلقائي: {}", if u.settings.keepalive { "مفعّل ✅" } else { "متوقف ⛔" }), "callback_data": "set:keep"}],
                [{"text": "⬅️ القائمة", "callback_data": "menu"}]
            ]);
            Some((format!("⚙️ <b>الإعدادات</b>\n\nالتأخير بين الأكواد في الدفعة: <b>{} ث</b>\nفحص الجلسات كل 20 دقيقة: <b>{}</b>", u.settings.delay_ms / 1000, if u.settings.keepalive { "مفعّل" } else { "متوقف" }), kb))
        }
        "set:delay" => {
            let step = if u.settings.delay_ms >= 20000 { 1000 } else { u.settings.delay_ms + 1000 };
            u.settings.delay_ms = step;
            Some((format!("⏱ التأخير بقى <b>{} ث</b>", step / 1000), json!([[{"text": "⬅️ الإعدادات", "callback_data": "settings"}]])))
        }
        "set:keep" => {
            u.settings.keepalive = !u.settings.keepalive;
            Some((format!("فحص الجلسات: <b>{}</b>", if u.settings.keepalive { "مفعّل" } else { "متوقف" }), json!([[{"text": "⬅️ الإعدادات", "callback_data": "settings"}]])))
        }
        d if d.starts_with("sw:") => {
            let i: usize = d[3..].parse().unwrap_or(0);
            if i < u.accounts.len() {
                u.active = i;
                Some((menu_text(&u), menu_kb()))
            } else {
                None
            }
        }
        d if d.starts_with("del:") => {
            let i: usize = d[4..].parse().unwrap_or(0);
            if i < u.accounts.len() {
                let email = u.accounts.remove(i).email;
                if u.active >= u.accounts.len() {
                    u.active = 0;
                }
                Some((format!("🗑 اتحذف: <b>{}</b>", esc(&email)), menu_kb()))
            } else {
                None
            }
        }
        _ => Some((menu_text(&u), menu_kb())),
    };

    bot.answer(cid, "");
    if let Some((text, kb)) = reply {
        bot.send_kb(chat, &text, kb);
    }
    let mut g = app.lock().unwrap();
    let step_keep = u.step.clone();
    let pending = u.pending.clone();
    *g.user(chat) = clone_user(&u);
    if let Some(entry) = g.users.get_mut(&chat) {
        entry.step = step_keep;
        entry.pending = pending;
    }
    save_app(&g);
}

fn handle_message(bot: &Arc<Bot>, app: &Arc<Mutex<App>>, chat: i64, text: &str) {
    {
        let guard = app.lock().unwrap();
        if !allowed(&guard, chat) {
            bot.send(chat, "البوت ده خاص.");
            return;
        }
    }
    let cmd = text.split_whitespace().next().unwrap_or("").to_lowercase();
    if cmd == "/start" || cmd == "/menu" || cmd == "/help" || text == "بدأنا" || text == "بداية" {
        let mut g = app.lock().unwrap();
        if g.owner.is_none() {
            g.owner = Some(chat);
            save_app(&g);
        }
        let u = g.user(chat).clone_user();
        drop(g);
        bot.send_kb(chat, &menu_text(&u), menu_kb());
        if cmd == "/start" {
            bot.send_kb(chat, &help_text(), menu_kb());
        }
        return;
    }
    if cmd == "/cancel" || text == "إلغاء" {
        let mut g = app.lock().unwrap();
        let mut u = g.user(chat).clone_user();
        u.step = Step::Idle;
        u.pending = Pending::default();
        *g.user(chat) = clone_user(&u);
        save_app(&g);
        bot.send_kb(chat, "اتلغى. رجعنا للقائمة.", menu_kb());
        return;
    }
    if cmd == "/id" {
        bot.send(chat, &format!("chat_id = <code>{chat}</code>"));
        return;
    }
    // ---- quick text commands (also useful from a script)
    let rest = text.split_once(char::is_whitespace).map(|(_, r)| r.trim().to_string()).unwrap_or_default();
    let quick: Option<&str> = match cmd.as_str() {
        "/menu" | "/start" => Some("menu"),
        "/gen" | "/توليد" => Some("gen"),
        "/status" | "/حالة" => Some("status"),
        "/accounts" | "/حساباتي" => Some("accounts"),
        "/refresh" | "/فحص" => Some("refresh"),
        "/export" | "/تصدير" => Some("export"),
        "/settings" | "/اعدادات" | "/إعدادات" => Some("settings"),
        "/redeem" | "/فك" => None,
        _ => None,
    };
    if cmd == "/redeem" || cmd == "/codes" || cmd == "/فك" {
        let (active, settings, accounts) = {
            let mut g = app.lock().unwrap();
            let u = g.user(chat);
            (u.active, u.settings.clone(), u.accounts.clone())
        };
        if rest.is_empty() {
            handle_callback(bot, app, chat, "", "redeem");
        } else {
            handle_codes(bot, app, chat, &rest, active, settings, accounts);
        }
        return;
    }
    if cmd == "/wake" && !rest.is_empty() {
        let (active, accounts) = {
            let mut g = app.lock().unwrap();
            let u = g.user(chat);
            (u.active, u.accounts.clone())
        };
        handle_wake(bot, app, chat, &rest, active, accounts);
        return;
    }
    if (cmd == "/cookie" || cmd == "/كوكيز") && !rest.is_empty() {
        handle_cookie(bot, app, chat, &rest);
        return;
    }
    if cmd == "/rename" && !rest.is_empty() {
        let mut g = app.lock().unwrap();
        let mut u = g.user(chat).clone_user();
        if let Some(a) = u.active_mut() {
            a.email = rest.clone();
        }
        *g.user(chat) = clone_user(&u);
        save_app(&g);
        drop(g);
        bot.send_kb(chat, format!("✅ الاسم بقى <b>{}</b>", esc(&rest)), menu_kb());
        return;
    }
    if cmd == "/del" && !rest.is_empty() {
        let mut g = app.lock().unwrap();
        let mut u = g.user(chat).clone_user();
        let before = u.accounts.len();
        u.accounts.retain(|a| a.email != rest);
        if u.active >= u.accounts.len() {
            u.active = 0;
        }
        let removed = before != u.accounts.len();
        *g.user(chat) = clone_user(&u);
        save_app(&g);
        drop(g);
        bot.send_kb(chat, if removed { format!("🗑 اتحذف: <b>{}</b>", esc(&rest)) } else { "مفيش حساب بالاسم ده.".to_string() }, menu_kb());
        return;
    }
    if cmd == "/add" {
        handle_callback(bot, app, chat, "", "add");
        return;
    }
    if let Some(data) = quick {
        handle_callback(bot, app, chat, "", data);
        return;
    }

    let (step, pending, active, settings, accounts) = {
        let mut g = app.lock().unwrap();
        let u = g.user(chat);
        (u.step.clone(), u.pending.clone(), u.active, u.settings.clone(), u.accounts.clone())
    };

    match step {
        Step::AwaitEmail => handle_email(bot, app, chat, text, pending),
        Step::AwaitOtp => handle_otp(bot, app, chat, text, pending),
        Step::AwaitCookie => handle_cookie(bot, app, chat, text),
        Step::AwaitCodes => handle_codes(bot, app, chat, text, active, settings, accounts),
        Step::AwaitWake => handle_wake(bot, app, chat, text, active, accounts),
        Step::Idle => {
            // quick commands without menu: raw codes / raw cookie / email
            if text.contains('@') && text.split_whitespace().count() == 1 {
                start_login(bot, app, chat, text);
            } else if text.contains("hatch_sess=") || text.contains("hatch_native_auth") {
                handle_cookie(bot, app, chat, text);
            } else {
                bot.send_kb(chat, "اختار من القائمة 👇", menu_kb());
            }
        }
    }
}

fn start_login(bot: &Arc<Bot>, app: &Arc<Mutex<App>>, chat: i64, raw: &str) {
    let mut m = Muse::new(BTreeMap::new());
    let r = m.restart();
    if r.status != 201 && r.status != 200 {
        bot.send_kb(chat, &format!("⚠️ الخدمة ما ردتش ({}) جرّب تاني.", r.status), menu_kb());
        return;
    }
    let csrf = r
        .json
        .get("csrf_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| m.cookies.get("hatch_native_auth_csrf").map(|v| v.split('.').next().unwrap_or("").to_string()))
        .unwrap_or_default();
    let mut g = app.lock().unwrap();
    let mut u = g.user(chat).clone_user();
    u.step = Step::AwaitEmail;
    u.pending = Pending { email: String::new(), region: "US".into(), csrf, cookies: m.cookies.clone() };
    *g.user(chat) = clone_user(&u);
    if let Some(e) = g.users.get_mut(&chat) {
        e.step = Step::AwaitEmail;
        e.pending = u.pending.clone();
    }
    save_app(&g);
    drop(g);
    handle_email(bot, app, chat, raw, u.pending);
}

fn handle_email(bot: &Arc<Bot>, app: &Arc<Mutex<App>>, chat: i64, text: &str, pending: Pending) {
    let mut parts = text.split('|');
    let email = parts.next().unwrap_or("").trim().to_string();
    let region = parts.next().unwrap_or("US").trim().to_uppercase();
    let region = if region.len() == 2 { region } else { "US".into() };
    if !email.contains('@') || email.len() < 5 {
        bot.send_kb(chat, "ده مش إيميل صحيح. ابعت الإيميل تاني.", back_kb());
        return;
    }
    let mut m = Muse::new(pending.cookies.clone());
    let r = m.send_otp(&email, &region, &pending.csrf);
    let reg_state = r.json.get("registration_state").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if reg_state == "password_required" {
        let mut g = app.lock().unwrap();
        let mut u = g.user(chat).clone_user();
        u.step = Step::AwaitCookie;
        *g.user(chat) = clone_user(&u);
        if let Some(e) = g.users.get_mut(&chat) { e.step = Step::AwaitCookie; }
        save_app(&g);
        drop(g);
        bot.send_kb(
            chat,
            "🔐 الحساب ده عليه <b>باسورد</b> مش كود OTP، فالطريق ده مش هيمشي.\n\nالبديل الأسرع: افتح muse.ai في المتصفح، سجّل دخول، وبعدين هات الكوكيز والصقها هنا:\n<code>hatch_sess=...; hatch_native_auth_temp=...; hatch_native_auth_device=...</code>\n\n(هتلاقيها في DevTools ← Application ← Cookies ← muse.ai)",
            back_kb(),
        );
        return;
    }
    if r.status == 201 || r.status == 200 {
        let flow = r.json.get("flow").and_then(|v| v.as_str()).unwrap_or("login");
        let has = r.json.get("has_muse_account").and_then(|v| v.as_bool()).unwrap_or(true);
        let mut g = app.lock().unwrap();
        let mut u = g.user(chat).clone_user();
        u.step = Step::AwaitOtp;
        u.pending = Pending { email: email.clone(), region, csrf: pending.csrf.clone(), cookies: m.cookies.clone() };
        *g.user(chat) = clone_user(&u);
        if let Some(e) = g.users.get_mut(&chat) {
            e.step = Step::AwaitOtp;
            e.pending = u.pending.clone();
        }
        save_app(&g);
        drop(g);
        bot.send_kb(
            chat,
            &format!(
                "✅ بعتنا كود على <b>{}</b>\nالنوع: {flow} · الحساب موجود: {}\n\nابعت الكود هنا (6 أرقام).\n\nمش جالك؟ ابعت <code>/resend</code>",
                esc(&email),
                if has { "نعم" } else { "لأ (تسجيل جديد)" }
            ),
            back_kb(),
        );
    } else {
        bot.send_kb(
            chat,
            &format!("⚠️ فشل إرسال الكود ({})\n<code>{}</code>", r.status, esc(&trim_body(&r.body, 200))),
            back_kb(),
        );
    }
}

fn handle_otp(bot: &Arc<Bot>, app: &Arc<Mutex<App>>, chat: i64, text: &str, pending: Pending) {
    if text.trim() == "/resend" {
        let mut m = Muse::new(pending.cookies.clone());
        let r = m.resend_otp(&pending.csrf);
        bot.send_kb(chat, &format!("إعادة الإرسال: {}", if r.status == 201 || r.status == 200 { "تم ✅" } else { "فشل ❌" }), back_kb());
        return;
    }
    let code: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
    if code.len() < 4 {
        bot.send_kb(chat, "الكود أرقام بس. ابعت الكود تاني.", back_kb());
        return;
    }
    let mut m = Muse::new(pending.cookies.clone());
    let r = m.confirm_otp(&code, &pending.csrf);
    if r.status == 200 || r.status == 201 {
        let sess = m.cookies.get("hatch_sess").cloned().unwrap_or_default();
        if sess.is_empty() {
            bot.send_kb(chat, "⚠️ الدخول تم بس مفيش جلسة اتخزنت. جرّب تاني.", back_kb());
            return;
        }
        let mut g = app.lock().unwrap();
        let mut u = g.user(chat).clone_user();
        let mut acc = Account { email: pending.email.clone(), cookies: m.cookies.clone(), created: now(), updated: now(), ok: true, note: String::new() };
        acc.cookies.entry("hatch_sess".into()).or_insert(sess);
        if let Some(pos) = u.accounts.iter().position(|a| a.email == acc.email) {
            u.accounts[pos] = acc;
            u.active = pos;
        } else {
            u.accounts.push(acc);
            u.active = u.accounts.len() - 1;
        }
        u.step = Step::Idle;
        u.pending = Pending::default();
        *g.user(chat) = clone_user(&u);
        g.users.get_mut(&chat).map(|e| e.step = Step::Idle);
        save_app(&g);
        let txt = format!("✅ <b>تم تسجيل الدخول</b>\n\nالحساب: <b>{}</b>\nالجلسة محفوظة وبتتجدد تلقائي.", esc(&pending.email));
        let menu = menu_text(&u);
        drop(g);
        bot.send_kb(chat, &txt, back_kb());
        bot.send_kb(chat, &menu, menu_kb());
    } else {
        let detail = r
            .json
            .get("display_detail")
            .or_else(|| r.json.get("detail"))
            .or_else(|| r.json.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        bot.send_kb(chat, &format!("❌ الكود مش مقبول ({})\n{}\n\nابعت كود جديد أو /resend", r.status, esc(detail)), back_kb());
    }
}

fn handle_cookie(bot: &Arc<Bot>, app: &Arc<Mutex<App>>, chat: i64, text: &str) {
    let raw = text.trim();
    if !raw.contains('=') {
        bot.send_kb(chat, "الكوكيز مش مظبوطة. لازم تكون بالشكل: <code>hatch_sess=...</code>", back_kb());
        return;
    }
    let mut m = Muse::from_cookie_string(raw);
    if !m.cookies.contains_key("hatch_sess") {
        bot.send_kb(chat, "⚠️ مفيش <code>hatch_sess</code> في الكوكيز — ده أهم واحد. هاته من المتصفح وارجع.", back_kb());
        return;
    }
    let r = m.invite_info();
    if r.status == 200 {
        let mut g = app.lock().unwrap();
        let mut u = g.user(chat).clone_user();
        let email = format!("session-{}", now());
        let acc = Account { email: email.clone(), cookies: m.cookies.clone(), created: now(), updated: now(), ok: true, note: "مستورد من المتصفح".into() };
        if let Some(pos) = u.accounts.iter().position(|a| a.email == acc.email) {
            u.accounts[pos] = acc;
            u.active = pos;
        } else {
            u.accounts.push(acc);
            u.active = u.accounts.len() - 1;
        }
        u.step = Step::Idle;
        let txt = format!("✅ <b>الجلسة اتقبلت</b>\n\nالحساب: <code>{email}</code>\n\nغيّر الاسم لو عايز: <code>/rename اسم</code>");
        *g.user(chat) = clone_user(&u);
        g.users.get_mut(&chat).map(|e| e.step = Step::Idle);
        save_app(&g);
        drop(g);
        bot.send_kb(chat, &txt, menu_kb());
    } else {
        bot.send_kb(chat, &format!("❌ الكوكيز مش شغالة ({})\n<code>{}</code>", r.status, esc(&trim_body(&r.body, 200))), back_kb());
    }
}

fn handle_codes(bot: &Arc<Bot>, app: &Arc<Mutex<App>>, chat: i64, text: &str, active: usize, settings: Settings, accounts: Vec<Account>) {
    let mut codes: Vec<String> = text
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .map(|s| s.trim().trim_matches(|c: char| c == '`' || c == '"' || c == '\'').to_uppercase())
        .filter(|s| s.len() >= 4 && s.chars().all(|c| c.is_ascii_alphanumeric()))
        .collect();
    codes.sort();
    codes.dedup();
    if codes.is_empty() {
        bot.send_kb(chat, "مفيش أكواد مفهومة. ابعت كل كود في سطر.", back_kb());
        return;
    }
    let Some(acc) = accounts.get(active).cloned() else {
        bot.send_kb(chat, "مفيش حساب.", back_kb());
        return;
    };
    {
        let mut g = app.lock().unwrap();
        let mut u = g.user(chat).clone_user();
        u.step = Step::Idle;
        *g.user(chat) = clone_user(&u);
        g.users.get_mut(&chat).map(|e| e.step = Step::Idle);
        save_app(&g);
    }
    let total = codes.len();
    bot.send_kb(chat, &format!("📥 بدأت فك <b>{total}</b> كود على <b>{}</b>\nتأخير {} ث بين كل كود…", esc(&acc.email), settings.delay_ms / 1000), back_kb());

    let bot2 = bot.clone();
    let app2 = app.clone();
    std::thread::spawn(move || {
        let mut m = Muse::new(acc.cookies.clone());
        let mut ok = 0usize;
        let mut bad: Vec<(String, String)> = Vec::new();
        for (i, code) in codes.iter().enumerate() {
            let r = m.redeem(code);
            if r.status == 200 && r.json.get("success").and_then(|v| v.as_bool()).unwrap_or(false) {
                ok += 1;
                let st = r.json.get("redemptionStatus").and_then(|v| v.as_str()).unwrap_or("");
                bot2.send(chat, &format!("✅ {}/{} — <code>{}</code> {st}", i + 1, total, esc(code)));
            } else {
                let why = r
                    .json
                    .get("display_detail")
                    .or_else(|| r.json.get("detail"))
                    .or_else(|| r.json.get("error"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("HTTP {}", r.status));
                bad.push((code.clone(), why.clone()));
                bot2.send(chat, &format!("❌ {}/{} — <code>{}</code> {}", i + 1, total, esc(code), esc(&why)));
            }
            if i + 1 < total {
                std::thread::sleep(Duration::from_millis(settings.delay_ms.max(1500)));
            }
        }
        let mut report = format!("📊 <b>خلص فك الأكواد</b>\n\nنجح: <b>{ok}</b> · فشل: <b>{}</b> · الإجمالي: {total}\n", bad.len());
        if !bad.is_empty() {
            report.push_str("\n<b>الفاشلة:</b>\n");
            for (c, w) in bad.iter().take(40) {
                report.push_str(&format!("• <code>{}</code> — {}\n", esc(c), esc(&trim_body(w, 60))));
            }
        }
        // persist refreshed cookies
        {
            let mut g = app2.lock().unwrap();
            if let Some(u) = g.users.get_mut(&chat) {
                if let Some(a) = u.accounts.get_mut(active) {
                    a.cookies = m.cookies.clone();
                    a.updated = now();
                }
            }
            save_app(&g);
        }
        bot2.send(chat, &report);
    });
}

fn handle_wake(bot: &Arc<Bot>, app: &Arc<Mutex<App>>, chat: i64, text: &str, active: usize, accounts: Vec<Account>) {
    let mut it = text.split_whitespace();
    let vm = it.next().unwrap_or("").trim().to_string();
    let open = it.next().unwrap_or("").trim().to_string();
    if vm.is_empty() {
        bot.send_kb(chat, "ابعت <code>vm_id</code> على الأقل.", back_kb());
        return;
    }
    {
        let mut g = app.lock().unwrap();
        let mut u = g.user(chat).clone_user();
        u.step = Step::Idle;
        *g.user(chat) = clone_user(&u);
        g.users.get_mut(&chat).map(|e| e.step = Step::Idle);
        save_app(&g);
    }
    let Some(acc) = accounts.get(active).cloned() else {
        bot.send_kb(chat, "مفيش حساب.", back_kb());
        return;
    };
    let mut m = Muse::new(acc.cookies.clone());
    let r = m.wake(&vm, &open);
    let txt = if r.status == 200 {
        format!("💤 <b>تم إرسال wake</b>\n\nالـVM: <code>{}</code>\nالنتيجة: <code>{}</code>\n\nافتح muse.ai وادخل على الشات، الـVM هيصحى خلال ثواني.", esc(&vm), esc(&trim_body(&r.body, 120)))
    } else {
        format!("⚠️ فشل الـwake ({})\n<code>{}</code>", r.status, esc(&trim_body(&r.body, 200)))
    };
    bot.send_kb(chat, &txt, menu_kb());
}
