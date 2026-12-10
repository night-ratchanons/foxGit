# ปล่อยเวอร์ชันใหม่ (สำหรับผู้ดูแลโปรเจกต์)

## Foxtrova production

- Download page: `https://foxtrova.com/#download-layers`.
- Signed update feed: `https://foxtrova.com/updates/foxlayers/{platform}.xml`.
- Release artifacts are hosted in the matching GitHub release (`releases/download/v<VERSION>/`).
- `UPDATE_ED_KEY` is the repository secret; the public key is tracked in `packaging/update-ed.pub`.
- The release workflow derives the artifact URL from its version, so no per-release URL variable is required.
- Before deploying, check the feeds against the release files with the app's own verification code:
  `FEEDS=<website-updates dir> FILES=<release files dir> cargo test release_feeds_check -- --ignored --nocapture`
  (every feed signed with `packaging/update-ed.pub`'s key, every file the right size and signature).
- **Installed copies update from GitHub through the website's address.** The release also carries the
  signed feeds (`macos-arm64.xml`, `macos-x64.xml`, `windows-x64.xml`, `linux-x64.xml`, `latest.json`),
  so `https://github.com/night-ratchanons/foxGit/releases/latest/download/<feed>` is always the newest
  published version. foxtrova.com (behind Cloudflare) redirects there with one rule — Cloudflare →
  foxtrova.com → Rules → Redirect Rules → *Wildcard pattern*: request URL
  `https://foxtrova.com/updates/foxlayers/*` → target URL
  `https://github.com/night-ratchanons/foxGit/releases/latest/download/${1}`, status 302. With it in
  place, **publishing the GitHub release is what updates everyone** (drafts and pre-releases never
  count as `latest`); the app still checks every feed and file against the Ed25519 key compiled into
  it, so the redirect can't hand out anything unsigned. Check it with
  `curl -sIL https://foxtrova.com/updates/foxlayers/macos-arm64.xml`.
- Without that rule: after reviewing and publishing the draft release, deploy the `website-updates` artifact to the website's `dist/updates/foxlayers/` directory and update the download links.
- Windows Setup, the portable ZIP, universal macOS DMG, Linux tarball and Debian package are release outputs. Without platform signing certificates, tell users the macOS and Windows downloads are not notarized / Authenticode-signed.

## ตั้งค่าครั้งแรก

1. **สร้าง repo บน GitHub แบบ public** แล้ว push โค้ดขึ้นไป
   ```bash
   git remote add origin https://github.com/<owner>/foxlayers.git
   git push -u origin main
   ```
   ไม่ต้องแก้ชื่อ repo ในโค้ด ตอน build บน GitHub Actions ลิงก์ About / Report a problem / ตัวเช็กอัปเดต
   จะใช้ชื่อ repo ที่ build อยู่ให้เอง (`GITHUB_REPOSITORY`)

2. **(ไม่บังคับ) Sign + notarize บน macOS** — ต้องมี Apple Developer Program ($99/ปี)
   ถ้าไม่ทำ ผู้ใช้ macOS ต้องคลิกขวา → Open ตอนเปิดครั้งแรก
   - สร้างใบรับรอง **Developer ID Application** แล้ว export เป็น `.p12`
   - ใส่ Secrets: `MACOS_CERTIFICATE` (= `base64 -i cert.p12 | pbcopy`), `MACOS_CERTIFICATE_PASSWORD`,
     `MACOS_SIGN_IDENTITY` (เช่น `Developer ID Application: Your Name (TEAMID)`),
     `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD` (app-specific password จาก appleid.apple.com)

3. **(แนะนำ) Key สำหรับเซ็นอัปเดตอัตโนมัติ** ทำครั้งเดียว
   ```bash
   brew install minisign
   scripts/update-key.sh                    # สร้าง packaging/update-key.pub + ~/.foxgit-release/update.key
   gh secret set UPDATE_SIGNING_KEY < ~/.foxgit-release/update.key
   git add packaging/update-key.pub && git commit -m "Update signing key"
   ```
   - public key ถูก build เข้าไปในแอป (`build.rs`) ตั้งแต่เวอร์ชันนั้นเป็นต้นไป แอปจะติดตั้งเองเฉพาะอัปเดตที่
     `SHA256SUMS.txt` มีลายเซ็น (`SHA256SUMS.txt.minisig`) จาก key นี้เท่านั้น
   - ถ้ามีไฟล์ public key แต่ลืมตั้ง secret workflow จะหยุดไม่ยอมปล่อย release
   - **เก็บ secret key สำรองไว้ให้ดี** (เช่นใน password manager) ถ้าทำหาย เวอร์ชันที่มี key นี้จะอัปเดตเองไม่ได้อีก
     ต้องให้ผู้ใช้โหลดเวอร์ชันใหม่เอง
   - ถ้ายังไม่มี key แอปจะเช็กแค่ SHA-256 (โหลดผ่าน HTTPS จาก GitHub)

## ทุกครั้งที่ปล่อยเวอร์ชัน

1. แก้ `version` ใน `Cargo.toml` (เช่น `0.2.0`) แล้วรัน `cargo build` ให้ `Cargo.lock` อัปเดต
2. เพิ่มหัวข้อ `## [0.2.0] - YYYY-MM-DD` ใน `CHANGELOG.md` (ข้อความส่วนนี้จะกลายเป็น release notes)
3. ถ้าเพิ่ม/อัปเดต dependency ให้สร้างรายการ license ใหม่:
   `python3 scripts/third-party-licenses.py > THIRD-PARTY-LICENSES.txt`
4. Commit แล้วสร้าง tag ให้ตรงกับเวอร์ชัน:
   ```bash
   git commit -am "Release 0.2.0"
   git tag v0.2.0
   git push origin main v0.2.0
   ```
5. GitHub Actions (workflow **Release**) จะ build ทั้ง 3 ระบบแล้วสร้าง **draft release** พร้อมไฟล์:
   `FoxLayers-0.2.0-macos.dmg`, `FoxLayers-0.2.0-windows-x64-setup.exe` (ตัวติดตั้ง Inno Setup),
   `FoxLayers-0.2.0-windows-x64.zip` (portable), `foxlayers_0.2.0_amd64.deb`,
   `FoxLayers-0.2.0-linux-x64.tar.gz`, `install.sh` / `install.ps1` (คำสั่งติดตั้งบรรทัดเดียว), `SHA256SUMS.txt`
   และ `SHA256SUMS.txt.minisig` (ถ้าตั้ง key เซ็นอัปเดตไว้)
6. เปิดหน้า Releases บน GitHub ตรวจ draft แล้วกด **Publish release**
   หลังจากนั้นผู้ใช้เวอร์ชันเก่าจะเห็นปุ่ม Update ภายใน 1 วัน

ทดสอบ build บนเครื่องก่อนปล่อยได้ด้วย `scripts/bundle-macos.sh --universal --dmg` (macOS)

## อัปเดตอัตโนมัติ (`src/update.rs`)

- แอปเช็ก release ล่าสุดวันละครั้ง ถ้าเปิดค้างไว้ก็เช็กซ้ำทุก 24 ชม.
  เจอเวอร์ชันใหม่จะโหลดใน background แล้วเช็ก SHA-256, ลายเซ็น minisign (ถ้ามี key) และ code signature บน macOS
  ปุ่มเขียวจะเปลี่ยนเป็น **Restart to update** ถ้าไม่กด จะติดตั้งให้เองตอนปิดแอป
  ปิดได้ใน Settings → Updates (ปิดแล้วจะโหลดก็ต่อเมื่อกดปุ่ม Update)
- วิธีติดตั้งขึ้นกับว่าติดตั้งแบบไหน (`update::Install`):
  - **macOS** สลับ `FoxLayers.app` หลังแอปปิด ถ้าขั้นไหนพังจะเก็บตัวเดิมไว้ แล้วเปิดตัวใหม่
  - **Windows** รัน Setup แบบเงียบ (`/VERYSILENT /RELAUNCH=1`) ตัว portable zip จะเปิดหน้าดาวน์โหลดแทน
  - **Linux** แทนไฟล์ binary ที่ติดตั้งจาก tar.gz ส่วนที่ติดตั้งจาก `.deb` จะเปิดหน้าดาวน์โหลด
- ล็อกการติดตั้ง: `<app data>/updates/update.log`
- **Mirror ในองค์กร**: ตั้ง `FOXGIT_UPDATE_URL` ให้ชี้ไปที่ JSON รูปแบบเดียวกับ GitHub `releases/latest`
  (`tag_name` + `assets[].name/browser_download_url`) แล้ววางไฟล์ release (รวม `SHA256SUMS.txt` และ `.minisig`) ไว้ข้างกัน
- ทดสอบบนเครื่อง: debug build รองรับ `FOXGIT_DEMO=update:downloading|ready|failed|confirm` (ดูหน้าตาปุ่ม)
  และ `FOXGIT_DEMO=updatenow` + `FOXGIT_UPDATE_URL` (ติดตั้งแล้วเปิดใหม่ทันทีที่โหลดเสร็จ)

### อัปเดตผ่านเว็บไซต์ (แบบ FOXTRACE)

FOXTRACE ใช้ Sparkle: แอปอ่าน appcast ที่ `https://foxtrace.app/updates/macos-arm64.xml` (ตัวฟีดและไฟล์ดาวน์โหลดเซ็นด้วย Ed25519)
FoxLayers อ่าน **รูปแบบเดียวกันเป๊ะ** (`src/update/appcast.rs` — ทดสอบกับฟีดจริงของ FOXTRACE แล้ว) แต่ทำงานได้ทั้ง macOS / Windows / Linux
และมีหน้าต่างแบบ Sparkle: release notes + **Install Update / Skip This Version / Remind Me Later**

ตั้งค่าครั้งแรก:
1. สร้าง key (ครั้งเดียวตลอดชีพ — ถ้าหาย เครื่องที่ติดตั้งไปแล้วจะอัปเดตต่อไม่ได้):
   ```bash
   cargo run --release -- appcast keygen          # → ~/.foxlayers-release/update-ed.key (เก็บเป็นความลับ)
   ```
   (ใช้ key จาก Sparkle ก็ได้: `generate_keys --account foxlayers` แล้ว `generate_keys --account foxlayers -x key.txt`)
2. เอา public key ที่พิมพ์ออกมาใส่ `packaging/update-ed.pub` และคัดลอก `packaging/update-feed.txt.example`
   เป็น `packaging/update-feed.txt` (ใส่ URL ของเว็บ) แล้ว commit ทั้งสองไฟล์ — build ถัดไปจะเช็กที่เว็บแทน GitHub
3. GitHub → Settings → Secrets: `UPDATE_ED_KEY` = เนื้อหาไฟล์ key, Variables: `UPDATE_DOWNLOAD_URL` = URL ที่เว็บให้ดาวน์โหลดไฟล์
   (เช่น `https://foxlayers.com/api/v1/download/` แบบ FOXTRACE)

ทุกครั้งที่ปล่อยเวอร์ชัน workflow จะสร้าง artifact **website-updates**: `macos-arm64.xml`, `macos-x64.xml`, `windows-x64.xml`,
`linux-x64.xml` (เซ็นแล้ว) + `latest.json` (เวอร์ชัน, notes, ลิงก์ดาวน์โหลดแต่ละระบบ — ให้หน้าดาวน์โหลดของเว็บใช้)
→ อัปโหลด `.xml` ไว้ที่ `/updates/` ของเว็บ และไฟล์ release ไว้ที่ URL ดาวน์โหลด ทำเองบนเครื่องก็ได้:
```bash
target/release/foxlayers appcast build --key ~/.foxlayers-release/update-ed.key --version 0.3.0 \
  --url https://foxlayers.com/api/v1/download/ --notes notes.md --out site/updates dist/*
```
- แอปเช็กวันละครั้ง (และจากเมนู 🦊 → Check for updates…) ฟีดที่ลายเซ็นไม่ตรง / ไฟล์ที่ลายเซ็นหรือขนาดไม่ตรงจะไม่ติดตั้งเด็ดขาด
- ทดสอบกับเว็บ staging: `FOXLAYERS_APPCAST=https://staging.example/updates/{platform}.xml` ตอนรัน (key ยังต้องตรงกับที่ compile ไว้)
- ดูหน้าต่าง: `FOXGIT_DEMO=update:offer|offerdownloading|offerready`

### เมื่อได้ Apple Developer ID

ใส่ secrets ตามหัวข้อ "Sign + notarize" ด้านบน ที่เหลือเป็นอัตโนมัติ:
- `scripts/bundle-macos.sh` sign ด้วย hardened runtime แล้ว notarize + staple ทั้งตัวแอปและ `.dmg`
  (แอปที่ตัวอัปเดตดึงออกจาก `.dmg` จึงมี ticket ติดมาด้วย)
- ตั้งแต่เวอร์ชันแรกที่ sign ด้วย Developer ID ตัวอัปเดตจะยอมติดตั้งเฉพาะแอปที่ sign โดย **Team ID เดียวกัน**
  ผ่าน CA ของ Apple เท่านั้น (`codesign -R "anchor apple generic and certificate leaf[subject.OU] = TEAM"`)
  ส่วนการอัปเดตจากเวอร์ชันที่ยัง ad-hoc ไปเป็นตัวที่ sign แล้วทำได้ปกติ
- ผลพลอยได้: macOS จะจำสิทธิ์ Keychain ข้ามเวอร์ชันได้ (แอป ad-hoc โดนถาม "Always Allow" ใหม่ทุกครั้งที่อัปเดต)

## ตัวติดตั้ง

- **คำสั่งบรรทัดเดียว** `packaging/install.sh` (macOS / Linux) และ `packaging/install.ps1` (Windows)
  ตอนปล่อย workflow จะแทน `__FOXGIT_REPO__` ด้วยชื่อ repo แล้วแนบเป็นไฟล์ใน release
  ลิงก์ `releases/latest/download/install.sh` จึงชี้ไปเวอร์ชันล่าสุดเสมอ ทั้งสองสคริปต์เช็ก `SHA256SUMS.txt` ก่อนติดตั้ง
  - ใช้ mirror ภายในองค์กรได้ด้วย `FOXGIT_DOWNLOAD_URL=<โฟลเดอร์ที่มีไฟล์ release> FOXGIT_VERSION=0.2.0`
  - ทดสอบบนเครื่อง: `FOXGIT_DOWNLOAD_URL=http://localhost:8000 FOXGIT_VERSION=x.y.z FOXGIT_APP_DIR=/tmp/apps sh packaging/install.sh`
- **Windows Setup** `packaging/windows/foxlayers.iss` (Inno Setup 6.3+) ติดตั้งแบบ per-user โดยไม่ต้องใช้ admin
  หน้าแรกเลือก "all users" ได้ มี Start menu, ไอคอนบน desktop (ถ้าเลือก), "Open in FoxLayers" ตอนคลิกขวาที่โฟลเดอร์, และ uninstaller
  ห้ามเปลี่ยน `AppId` เพราะ Windows ใช้มันหาตัวที่ติดตั้งไว้แล้วตอนอัปเดต

## Icon

ต้นฉบับคือ `assets/icon/foxlayers.svg` ถ้าแก้ให้สร้างไฟล์ทุกขนาดใหม่ (`.png`, `.icns`, `.ico`):
`cargo install resvg && scripts/make-icons.sh`
