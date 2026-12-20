# MUSE TURBO BOT

بوت تليجرام كامل لإدارة حساب Muse (muse.ai / Hatch): تسجيل دخول بـ OTP، حفظ الجلسة وتجديدها، توليد أكواد الدعوة، فك الأكواد دفعة واحدة، إيقاظ الـVM، ولوحة حالة.

مبني على الـendpoints الحقيقية المستخرجة من الـcapture (مش تخمين):

| العملية | Endpoint |
|---|---|
| تهيئة الدخول + CSRF | `POST /api/auth/native/restart` |
| إرسال الكود | `POST /api/auth/native/send-otp` |
| تأكيد الكود | `POST /api/auth/native/confirm-otp` |
| إعادة إرسال | `POST /api/auth/native/resend-otp` |
| حالة الدعوة | `GET /api/hatch/invite` |
| توليد كود | `POST /api/hatch/invite` |
| دعوات الميزة | `GET /api/hatch/feature-invites/mine` |
| فك كود | `POST /api/hatch/invite-code/redeem` |
| إيقاظ VM | `POST /api/hatch/vm/wake` |
| stateful sharing | `POST /api/hatch/stateful-sharing` |

## التشغيل

```bash
cp bot.env.example .env      # بعدين حط التوكن
set -a; . ./.env; set +a
./zaka-rust-bot
```

أو:

```bash
BOT_TOKEN="123456:ABC" OWNER_ID="123456789" ./zaka-rust-bot
```

- `BOT_TOKEN` — توكن البوت من @BotFather (إلزامي)
- `OWNER_ID` — آيدي تليجرام بتاعك (اختياري؛ لو مش محدد، أول واحد يعمل /start يبقى المالك)
- `DATA_DIR` — مكان تخزين الجلسات (افتراضي `./data`)
- `MUSE_PROXY` — بروكسي اختياري لكل طلبات muse.ai، مثال `http://user:pass@host:8080`

## النشر على Railway

المشروع مجهز للعمل على Railway كـ worker من خلال `Dockerfile`، ولا يحتاج إلى HTTP port. بعد ربط مستودع GitHub بالمشروع في Railway، أضف متغيرات البيئة التالية من تبويب **Variables**:

- `BOT_TOKEN` — توكن البوت من `@BotFather` (إلزامي).
- `OWNER_ID` — آيدي Telegram الخاص بالمالك (موصى به).
- `DATA_DIR=/data` — مسار البيانات داخل الـvolume.
- `MUSE_PROXY` — اختياري.

أضف Volume دائمًا في Railway واربطه بالمسار `/data`، لأن `data/state.json` يحتوي على جلسات الحسابات وإزاحة Telegram. بدون Volume ستضيع الجلسات عند إعادة النشر أو إعادة التشغيل.

ملف `railway.toml` يفعّل إعادة التشغيل تلقائيًا عند فشل الـworker.

## أوامر البوت

| الأمر | الوظيفة |
|---|---|
| `/start` | القائمة الرئيسية |
| `/add` | إضافة حساب بـ OTP |
| `/cookie hatch_sess=...; ...` | استيراد جلسة من المتصفح |
| `/status` | حالة الحساب (دعوات / أكواد / VM) |
| `/gen` | توليد كود دعوة |
| `/codes 6FQMQD 63KY8H` | فك أكواد دفعة |
| `/wake <vm_id> <open_id>` | إيقاظ VM |
| `/accounts` | الحسابات والتبديل بينها |
| `/refresh` | فحص كل الجلسات |
| `/export` | تصدير جلسة الحساب النشط |
| `/rename <اسم>` | تسمية الحساب |
| `/del <اسم>` | حذف حساب |
| `/settings` | التأخير وفحص الجلسات التلقائي |
| `/cancel` | إلغاء أي خطوة |
| `/id` | آيدي الشات |

## تشخيص سريع (من غير تليجرام)

```bash
./zaka-rust-bot --restart              # بيختبر الـhandshake و CSRF
./zaka-rust-bot --login-test a@b.com   # بيختبر إرسال الكود
./zaka-rust-bot --check "hatch_sess=..."  # بيفحص جلسة موجودة
./zaka-rust-bot --probe "hatch_sess=..."  # قراءة حالة الحساب كاملة (دعوات + ميزات)
```

## يعني إيه «الجلسة»

- الجلسة = كوكيز muse.ai، وأهمها `hatch_sess` + `hatch_native_auth_temp` + `hatch_native_auth_device`.
- بعد ما تسجّل دخول مرة، البوت بيحفظها في `data/state.json` وبيستخدمها في كل الطلبات.
- كل 20 دقيقة البوت بيعمل فحص تلقائي؛ لو الجلسة وقعت بيقولك فورًا.
- `hatch_native_auth_csrf` عمره 10 دقايق، بيتولّد تلقائي مع كل تسجيل دخول — مش محتاج تحفظه.

## ملاحظات

- التأخير الافتراضي بين الأكواد 4 ثواني (قابل للتغيير من `/settings`). منزلوش لصفر: السيرفر بيرفض الباتش السريع.
- الحسابات اللي عليها باسورد مش بتقبل OTP — استخدم استيراد الكوكيز بدلها.
- البيانات كلها محلية عندك في `data/`، مفيش أي حاجة بتتبعت لطرف تالت.
