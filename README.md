<p align="center"><img src="assets/icon/foxlayers-1024.png" width="140" alt="FoxLayers"></p>

<h1 align="center">FoxLayers</h1>

<p align="center">ที่ทำงานกับ AI ที่มี Git ในตัว — สั่งงาน agent, รีวิว, merge และจัดการ repo ได้ในหน้าต่างเดียว · เร็ว เบา — macOS · Windows · Linux</p>

<p align="center"><a href="../../releases/latest"><b>⬇ ดาวน์โหลดเวอร์ชันล่าสุด</b></a></p>

![Home](docs/screenshots/home.png)

<sub>ภาพหน้าจอทั้งหมดมาจาก repo ตัวอย่างของ `scripts/demo-repos.sh` และแชต agent จำลอง (ถ่ายด้วย `FOXGIT_DEMO` + `FOXGIT_SHOT` ในโหมด debug) ไม่ใช่โปรเจกต์จริง</sub>

## ดาวน์โหลดและติดตั้ง

**ง่ายสุด: คำสั่งเดียว** ใช้ได้ทั้งติดตั้งครั้งแรกและอัปเดต ตัวสคริปต์จะโหลดเวอร์ชันล่าสุด เช็ก SHA-256 แล้วติดตั้งให้

macOS / Linux (วางใน Terminal):

```sh
curl -fsSL https://github.com/night-ratchanons/foxGit/releases/latest/download/install.sh | sh
```

Windows (วางใน PowerShell ไม่ต้องใช้สิทธิ์ admin):

```powershell
irm https://github.com/night-ratchanons/foxGit/releases/latest/download/install.ps1 | iex
```

- macOS: ติดตั้งลง `/Applications` และไม่ขึ้นเตือน "unidentified developer"
- Windows: ติดตั้งลง `%LOCALAPPDATA%\Programs\FoxLayers` มีไอคอนใน Start menu และลบได้จาก Settings → Apps
- Linux: ติดตั้งลง `~/.local/bin` และเพิ่มเข้าเมนูแอป ไม่ต้องใช้ root

**หรือโหลดไฟล์เอง** จากหน้า [**Releases**](../../releases/latest)

| เครื่อง | ไฟล์ | วิธีติดตั้ง |
|---|---|---|
| **macOS** 11 ขึ้นไป (Apple Silicon และ Intel) | `FoxLayers-x.y.z-macos.dmg` | เปิดไฟล์ แล้วลาก FoxLayers ไปไว้ใน Applications |
| **Windows** 10/11 (64-bit) | `FoxLayers-x.y.z-windows-x64-setup.exe` | ดับเบิลคลิกแล้วกด Install ได้ไอคอนใน Start menu เลือกเพิ่ม "Open in FoxLayers" ตอนคลิกขวาที่โฟลเดอร์ได้ |
| Windows แบบ portable | `FoxLayers-x.y.z-windows-x64.zip` | แตกไฟล์ แล้วเปิด `FoxLayers.exe` (วางไว้โฟลเดอร์ไหนก็ได้) |
| **Ubuntu / Debian** | `foxlayers_x.y.z_amd64.deb` | `sudo apt install ./foxlayers_*.deb` |
| **Linux อื่น ๆ** (x86-64) | `FoxLayers-x.y.z-linux-x64.tar.gz` | แตกไฟล์ แล้วรัน `./install.sh` (ไม่ต้องใช้ root) |

**ต้องมี Git ในเครื่อง** ถ้ายังไม่มี FoxLayers จะขึ้นแถบเตือนพร้อมปุ่มดาวน์โหลด
- macOS: `xcode-select --install` (หรือ `brew install git`)
- Windows: `winget install --id Git.Git -e` (หรือ https://git-scm.com/downloads)
- Linux: ติดตั้งผ่าน package manager เช่น `sudo apt install git`

**เปิดครั้งแรก** (ถ้าโหลดไฟล์เองจากหน้า Releases ถ้าติดตั้งด้วยคำสั่งข้างบน macOS จะไม่ถามข้อนี้)
- **macOS** ถ้าขึ้นว่า "cannot be opened / developer cannot be verified" ให้คลิกขวาที่ FoxLayers แล้วเลือก **Open** หรือไปที่ System Settings → Privacy & Security → **Open Anyway** (ทำครั้งเดียว)
- **Windows** ถ้า SmartScreen ขึ้นว่า "Windows protected your PC" ให้กด **More info** → **Run anyway**
- ถ้าล็อกอิน GitHub ไว้ macOS อาจถามสิทธิ์เข้า Keychain ให้กด **Always Allow**

**อัปเดตอัตโนมัติ** FoxLayers เช็กเวอร์ชันใหม่วันละครั้ง ถ้าเจอจะโหลดเก็บไว้ใน background และตรวจไฟล์ก่อน
แล้วติดตั้งให้ตอนปิดโปรแกรม หรือกด **Restart to update** สีเขียวที่ toolbar เพื่ออัปเดตทันที
ปิดได้ใน Settings → Updates (ใช้ได้กับ macOS, Windows ที่ติดตั้งด้วย Setup และ Linux ที่ติดตั้งจาก tar.gz
ถ้าติดตั้งแบบอื่น ปุ่ม Update จะเปิดหน้าดาวน์โหลด)

## ความสามารถ

![History](docs/screenshots/history.png)

| ส่วน | ทำอะไรได้ |
|---|---|
| **Home (หน้าแรก)** | เปิดโปรแกรมมาเริ่มงานได้ทันที: กล่องสั่งงานใหญ่ พิมพ์งาน เลือก **โปรเจกต์ / branch ตั้งต้น / agent + model / Chat หรือ Terminal / Plan first** แล้วกด **Start ⌘↩** FoxLayers เปิด workspace ใหม่ (branch + สำเนาโค้ด) ให้ AI ทำทันที หรือ **Open empty chat** · ปุ่มไอเดียลัด · 3 คอลัมน์ **Needs you / Working / Ready for review** จากทุกโปรเจกต์ (บอก step n/m หรือเวลา มีปุ่ม View diff / Merge / PR) · **Tasks** จาก GitHub / Linear / ClickUp ติ๊กหลายงานแล้ว **▶ One by one** (แชตเดียวทำทีละงานเป็น Steps) หรือ **⚡ Side by side** (แยกแชตละงาน) · การ์ดโปรเจกต์ (branch, ไฟล์ที่แก้, CI, จำนวน agent) · ด้านขวา: **โควตา AI** Claude / Codex, Automations ที่จะรัน, CI ล่าสุด, PR ที่รอคุณรีวิว |
| **เมนูซ้ายแบบ "Project มาก่อน" (3 ระดับ)** | **ระดับ 1 — แถบโปรเจกต์** ซ้ายสุด: ⌂ Home แล้วตามด้วยโปรเจกต์ที่เปิดเป็นไอคอนสี่เหลี่ยมสี (อักษรย่อ, แถบขาว = โปรเจกต์ที่อยู่, ตัวเลขเหลือง = มีแชตรอคุณ, จุดเขียว = dev server รันอยู่) ลากเรียงได้ คลิกขวา ปิด / เปิดใน Finder / editor / Terminal / คัดลอก path · `+` เปิดโฟลเดอร์หรือ clone · ด้านล่าง 🔔 แจ้งเตือน, ⚙ Settings, บัญชี · **ระดับ 2 — เมนูของโปรเจกต์**: ชื่อโปรเจกต์ (▾), **ชิป branch** กดสลับ branch (ค้นได้ + New branch…), **↓ Pull** / **↑ Push** แล้วตามด้วยกลุ่ม **✦ AI** (+ New chat `⌘N`, แชตของโปรเจกต์นี้พร้อมสถานะ, Board, Automations) · **⎇ Git** (Changes, History, branch แบบโฟลเดอร์, stash, tag, remote, worktree) · **◎ GitHub** (Pull requests, Issues, Actions, Releases, CI ของ branch) · **⟨⟩ Code** (Files, Search, Run, Terminal) · **☑ Tasks** (ClickUp / GitHub / Linear ของโปรเจกต์นี้) — ยุบ–ขยายได้ ตอนยุบเหลือบรรทัดสรุป (`● 1 · ! 1`, `± 3`, `PR 2 · CI ●`, `● dev`, `CU 6`) จำแยกตามโปรเจกต์ · เลือก ⌂ Home จะเป็นเมนู Overview, รอคุณ / กำลังทำ / พร้อมรีวิว (ทุกโปรเจกต์), Tasks ทุกโปรเจกต์, AI usage, Automations, Board ทุกโปรเจกต์ · **ระดับ 3 — เนื้อหา** ตามที่เลือก · แถบบนบาง ๆ: `โปรเจกต์ › กลุ่ม › รายการ`, ช่อง Jump `⌘K`, โควตา AI · หน้าต่างแคบเมนูยุบเหลือไอคอน |
| **แท็บโปรเจกต์** | เปิดหลาย repo ในหน้าต่างเดียว สลับด้วย `⌘1…9` / `Ctrl+Tab` หรือเมนูชื่อโปรเจกต์ที่แถบบน · อยากได้แท็บแบบเบราว์เซอร์เหมือนเดิม (จุดสีประจำโปรเจกต์, branch, ↑↓, ลากเรียง) เปิดได้ที่ Settings → Appearance → **Show project tabs** · เปิดโปรแกรมใหม่ได้โปรเจกต์เดิมกลับมาครบ |
| **History** | กราฟ commit สีตาม branch, ป้าย branch/remote/tag, ค้นหาจากข้อความ/ผู้เขียน/SHA, **ลากปรับความกว้างคอลัมน์ได้** (ดับเบิลคลิกเส้นแบ่งเพื่อคืนค่าเดิม) · **กรอง** เฉพาะ branch ปัจจุบัน, First-parent, ตามผู้เขียน / ช่วงวันที่ / path · ซ่อน branch จากกราฟด้วย 👁, **Solo** หรือ **Pin** ไว้เลนซ้ายสุด · ตรา **ลายเซ็น commit** (✔ Verified / key ไม่น่าเชื่อถือ / ลายเซ็นเสีย) และตั้งค่าเซ็น GPG / SSH ใน Settings → Commit signing |
| **แก้ history** | คลิกขวา commit ของ branch ปัจจุบัน: **Edit message…**, **Squash / Fixup into parent**, **Move up / down**, **Drop commit…** หรือ ⌘/Ctrl-click เลือกหลาย commit แล้ว **Squash N selected…** · **ลากแถว commit** เพื่อสลับลำดับ ทุกอย่างรันเป็น `git rebase -i` จริงและกด ⌘Z ย้อนได้ · **Bisect** หา commit แรกที่พัง (Good / Bad / Skip หรือ **Run command…** ให้รันเทสต์เอง) |
| **Branch แบ่งโฟลเดอร์** | `feature/login`, `feature/ui` รวมอยู่ในโฟลเดอร์ `feature` ทั้ง branch ในเครื่องและ remote กดยุบ/ขยายได้ |
| **File Status** | stage / unstage / discard ทีละไฟล์ **ทีละ hunk หรือทีละบรรทัด** (คลิกหรือลากเลือกบรรทัด + / −) รองรับ CRLF, ไฟล์ไม่มี newline ท้ายไฟล์, encoding ที่ไม่ใช่ UTF-8 และชื่อไฟล์ภาษาไทย · ไฟล์ใหม่และไฟล์ที่ลบก็ stage ทีละบรรทัดได้ · สลับ **List / Tree** ดูไฟล์เป็นโฟลเดอร์ (stage / discard ทั้งโฟลเดอร์ได้) |
| **Diff** | **ไฮไลต์ syntax** ~200 ภาษา (TypeScript, Vue, Rust, Python, Go …) · สลับ **Unified / Split** ดูเก่า-ใหม่ซ้ายขวา stage ได้เหมือนเดิม · เมนู ⋯ ตั้ง **ignore whitespace**, แสดงช่องว่าง/แท็บ, ความกว้างแท็บ · **รูปภาพ** แสดงเป็นภาพ (Side by side / Swipe / Onion skin) · ไฟล์ Markdown กด **Preview** ดูแบบจัดรูปแล้ว |
| **Commit** | Amend, "Commit & Push" ทีเดียว, ⌘/Ctrl + Enter · **message template**, **✚ Co-author**, แถว **Conventional Commits** (type / scope / breaking), **Options ▾**: ข้าม hooks, Sign-off, เซ็น commit, เปลี่ยนผู้เขียน · **Absorb…** ส่งแต่ละส่วนที่ stage ไว้เข้าไปใน commit เดิมที่แก้บรรทัดนั้นให้เอง |
| **Stash / Patch / .gitignore** | ปุ่ม **Stash** มีหน้าต่างใส่ข้อความ, รวมไฟล์ใหม่, เก็บเฉพาะที่ stage หรือเฉพาะไฟล์ที่เลือก · คลิก stash ใน sidebar ดูไฟล์และ diff แล้ว Apply / Pop / สร้าง branch / Rename / Drop หรือ restore ทีละไฟล์ · **Create patch / Copy as patch / Apply patch…** (ลง working copy, index หรือเป็น commit ด้วย `git am`) · คลิกขวาไฟล์ → **Ignore ▸** และ **Add .gitignore template…** |
| **Branch / Remote** | สร้าง, checkout, merge, rebase, ลบ, push (ตั้ง upstream / force-with-lease), pull (merge/rebase), fetch, clone, auto-fetch ทุกแท็บใน background · **Rename** (ทั้งในเครื่องและบน remote), **Set / Unset upstream**, checkout branch ของ remote เป็น branch ในเครื่อง, ลบบน origin · **ลาก branch ไปวางบน branch** เพื่อ Merge / Rebase / สร้าง PR · Merge มีหน้าต่างเลือกแบบ (no-ff / ff-only / squash) พร้อม **เช็ก conflict ล่วงหน้า** ก่อนรันจริง · Tag: ดูรายละเอียด, push, ลบบน origin, สร้างแบบ annotated / signed |
| **Worktree / Git Flow** | ส่วน **WORKTREES** ใน sidebar: สร้าง worktree ใหม่ (เปิดเป็นแท็บให้), Lock / Unlock, Remove, Prune · **Git Flow** (Repository → Git Flow): Initialize, Start / Finish feature · release · hotfix โดยไม่ต้องลง git-flow เห็นทุกคำสั่งก่อนรัน ถ้าติด conflict กด **Continue finish** ทำต่อ |
| **Submodule / Git LFS / Clone ขั้นสูง** | ส่วน **SUBMODULES**: สถานะแต่ละตัว, Initialize & update, Update, Sync / Change URL, เปิดเป็นแท็บ, Add / Remove · diff ของ submodule บอก commit ที่เปลี่ยน · **Git LFS**: Track pattern, Fetch / Pull, **Lock / Unlock** ไฟล์, ไฟล์ pointer แสดงขนาดจริง · Clone เลือก branch, **shallow**, submodules, partial clone และ **sparse checkout** เฉพาะบางโฟลเดอร์ได้ |
| **Git (Changes / History)** | กลุ่ม ⎇ Git ในเมนูโปรเจกต์ (`⌘⇧G`): Changes และ History เต็มความกว้าง พร้อมปุ่ม git (Commit, Fetch, Branch, Stash, Git Flow, ☰ Repository, Refresh, Log) ส่วน branch / remote / tag / stash / submodule / worktree อยู่ในกลุ่ม Git ของเมนู (คลิกขวา ลากวาง ซ่อน/solo/pin ได้เหมือนเดิม) |
| **Files (Code)** | กลุ่ม ⟨⟩ Code → **Files**: ไฟล์ของโปรเจกต์เป็นต้นไม้ พรีวิว Markdown / รูป / โค้ด, เปิดใน editor, Reveal, "Mention" เปิดแชตใหม่เกี่ยวกับไฟล์นั้น |
| **Pull request ในโปรแกรม** | โหมด **GitHub**: รายการ PR / issue (open / closed), อ่านคำอธิบาย คอมเมนต์ review, ดู **Files** (patch ทุกไฟล์) และ **Checks** (สถานะ CI), **Merge** (merge / squash / rebase), **Approve**, **Request changes**, คอมเมนต์, ปิด/เปิดใหม่, **Checkout** PR มาเป็น branch `pr/<เลข>` (PR จาก fork ก็ได้) และกด **New pull request** สร้าง PR ได้เลย (push ให้ก่อนถ้ายังไม่ได้ push, เลือก base เป็น default branch ของ GitHub ให้) issue กด **Ask an agent** ให้ AI ทำต่อได้ |
| **สร้าง PR แบบหน้า GitHub** | หน้า **Open a pull request** กรอกเหมือนบน GitHub: เลือก base ← compare จาก branch บน remote (หรือ branch ในเครื่อง ระบบ push ให้ก่อน), เช็ก **✔ Able to merge / × conflict**, ช่อง title + description มี **Write / Preview**, ใช้ **PR template** ของ repo, **suggest ข้อความแบบ GitHub** (1 commit → ใช้ข้อความ commit, หลาย commit → ชื่อ branch), **✨ Suggest** ให้ Claude Code เขียนให้จาก diff, **Link issue** (`Closes #n`), **Reviewers / Assignees / Labels / Milestone**, สร้างเป็น **draft** ได้ และดูรายการ commit / ไฟล์ที่เปลี่ยนด้านล่าง · บทสนทนาใน PR/issue แสดง Markdown สวยแล้ว |
| **CI ของ commit** | เลือก commit ใน History จะเห็นสถานะ CI (✔ / × / กำลังรัน) และลิงก์ไปดูแต่ละ check |
| **แก้ conflict** | ไฟล์ที่ conflict เปิดเป็นการ์ดทีละจุด กด **Use ours / Use theirs / Both** แล้ว **Save & mark resolved** หรือเลือกทั้งไฟล์, เปิดใน editor, ใช้ merge tool แถบด้านบนบอกว่ากำลัง merge / rebase / cherry-pick อยู่ พร้อมปุ่ม **Continue** และ **Abort** |
| **Run (รันโปรเจกต์)** | กลุ่ม ⟨⟩ Code → **Run** ในเมนูโปรเจกต์ (คลิกขวาดู script ทั้งหมด): script ใน `package.json` (ใช้ pnpm / yarn / bun / npm ตาม lockfile), Cargo, Makefile, Go รันใน terminal ด้านล่าง ถ้า dev server พิมพ์ URL `localhost` จะมีปุ่มเปิดในเบราว์เซอร์ |
| **ค้นในไฟล์** | โหมด 🔍 **Search** (`Ctrl + Shift + F`): ค้นด้วย `git grep` (ตัวพิมพ์เล็ก/ใหญ่, ทั้งคำ, regex, ไฟล์ใหม่) คลิกผลลัพธ์เปิด editor ที่บรรทัดนั้น |
| **✨ เขียน commit message ให้** | ปุ่ม **✨ Write message** ในกล่อง commit: Claude Code อ่าน diff ที่ stage ไว้แล้วเขียนข้อความตามสไตล์ commit เดิมของ repo |
| **Jump bar / Command palette** | ช่อง Jump กลางแถบบน หรือ `⌘K` (macOS) / `Ctrl + Shift + P`: ค้นทุกคำสั่ง, **workspace** (แชต agent และโฟลเดอร์ของทุกโปรเจกต์), **task** จาก GitHub, **ไฟล์** ของโปรเจกต์ (เปิดแก้เร็ว ๆ), branch, script, โปรเจกต์ และการตั้งค่าในช่องเดียว |
| **Dashboard** | **Projects → Dashboard**: ทุกโปรเจกต์ที่เปิดอยู่ในหน้าเดียว (branch, ↑↓, ไฟล์ที่แก้, conflict, script ที่รันอยู่, แชต agent) |
| **Settings** | `Ctrl + ,`: ธีม, ขนาดตัวอักษร terminal, editor ที่ใช้, agent เริ่มต้น, auto-fetch, ชื่อ/อีเมลผู้เขียนของ repo นี้ |
| **แก้ไฟล์เร็ว ๆ / หน้าต่างเดียว** | ปุ่ม **Edit** ที่หัว diff แก้ไฟล์ได้ในโปรแกรม (`⌘S` บันทึก) หรือ ↗ เปิดใน editor ที่บรรทัดที่แก้ · สั่ง `foxlayers <โฟลเดอร์>` ตอนที่เปิดโปรแกรมอยู่แล้วจะเปิดเป็นแท็บในหน้าต่างเดิม ลากโฟลเดอร์มาวางที่หน้าต่างก็ได้ · แจ้งเตือนของระบบเมื่อ agent ทำงานเสร็จหรือ push/pull เสร็จตอนที่อยู่หน้าต่างอื่น |
| **AI agents (แชตสั่งงาน)** | แถบซ้ายสุด ✨ **Agents → New chat** พิมพ์งานแล้วเลือก **Claude Code / Codex / Hermes** (ตัวที่ลงไว้ในเครื่อง) agent ทำงานในสำเนาแยก (git worktree, branch `agent/…`) ไม่แตะโฟลเดอร์ของคุณ เห็นความคืบหน้าสด พิมพ์คุยต่อได้ตลอด (ระหว่างทำงานข้อความจะเข้าคิว) เสร็จแล้วกด **Review changes** เพื่อคัดเก็บทีละ hunk/บรรทัด แล้ว **Merge** หรือ **Discard** แต่ละแชตมีแท็บ **Terminal** (terminal จริงในสำเนาของ agent กด "Continue in Claude Code" เพื่อเปิด agent แบบเต็มจอต่อ session เดิม), ปุ่ม **Open in Cursor / VS Code / Zed**, **Open in Terminal app** และ **Push & PR** |
| **หน้าแชตแบบ workbench** | หน้าแชตแต่ละอันจัดแบบ IDE: **หัวแชต** มีชื่องานกับ pill (`⎇ branch`, from base, สถานะ + เวลา เช่น ● Working 2:13 / Needs you / Ready for review, model, ClickUp, ค่าใช้จ่าย) และ **ปุ่มหลักที่เปลี่ยนตามสถานะ** — ■ Stop (Esc) ตอนทำงาน · **Review & merge ▾** เมื่อเสร็จและมีของให้ดู · **Answer** เมื่อรอคุณ · ⋯ รวมคำสั่งอื่น · **บทสนทนา**: ข้อความของคุณเป็นบับเบิลขวา (บอกด้วยว่า "step 2 of 4 · sent automatically" / from ClickUp / auto-test), **tool call ทั้งเทิร์นยุบเป็นแถวเดียว** ("6 actions · Read … · Edited a.rs +32 −4 · Ran cargo test" กดชิปไฟล์แล้วเปิดด้านขวา), **การ์ดสรุปทุกเทิร์น** (ไฟล์, ผลเทสต์, เวลา, ค่าใช้จ่าย, checkpoint ↶) และ **บรรทัดสถานะสด** ("● editing tests/orders.rs · 0:42 · Esc to stop") · **กล่องพิมพ์ใบเดียว**: ถาด Steps ติดด้านบน (⏸ Pause, edit ▾), ชิปไฟล์/รูปที่แนบ, `@` เลือกไฟล์, `/` คำสั่งสำเร็จรูป, model, Chat \| Plan, ⚙ (รันคำสั่ง, Auto-test, Auto PR), 📎, 📷, **Send ⌘↩** (ระหว่างทำงานเป็น Queue) · **Inspector ขวา** (`⌘B` ซ่อน/แสดง, `⌘⌥1–4` สลับแท็บ, ลากขยายได้): **Changes** (diff สีตามภาษา ไฟล์ที่กำลังแก้มี ● editing เลือกบรรทัดแล้วคอมเมนต์ส่งให้ agent), **Files**, **Steps**, **Info** (branch, สำเนา, agent/model, token, ClickUp, checkpoint ทั้งหมดกดย้อนได้) · ใต้แท็บเป็น **Terminal** ของแชต (▶ Run app, ลิงก์ localhost, Continue in Claude Code, ⤢ ขยายแทนแชต) · ท้าย inspector: "2 files · ahead 1" **Push & PR** และ **Merge into main ▾** (Squash, Open as tab, Discard) |
| **Agents แบบ workspace** | New chat เลือกโหมด Chat/Terminal (แชตแบบ Terminal ใช้หน้าจอเต็มของ agent เป็นพื้นที่หลัก สลับ Chat \| Terminal ที่หัวแชต), **model**, **profile**, **Plan first** และสั่ง **หลาย agent / หลายรอบพร้อมกัน** แล้วเทียบผลบน **Board** · คำสั่งสำเร็จรูป (Write tests, Review yourself, Explain … เพิ่มเองได้ใน Settings) พิมพ์ `/` ในกล่องพิมพ์ · เมนู ⋯: Rename, Fork, Review with…, Retry with another agent, Update from base, Run tests, Continue in Claude Code, เปิดใน editor / Terminal app, Workspace setup, CLAUDE.md · **Profiles** แยกบัญชี/ค่าตั้งของ Claude Code / Codex / Hermes |
| **Agent ขั้นสูง (เอาจากเครื่องมือชั้นนำ)** | **Checkpoint ทุกข้อความ** ชี้ที่ข้อความแล้วกด ↶ ย้อนไฟล์กลับได้ (มี Undo) · **Fork chat** แตกแชตใหม่จากสถานะปัจจุบัน · **Workspace setup** ต่อ repo (copy `.env`, `pnpm install`, คำสั่ง run/test, พอร์ตแยก `$FOXGIT_PORT`) · **Auto-test** รันเทสต์หลังทุกรอบ ถ้าพังส่งผลกลับให้ agent แก้เอง (สูงสุด 3 รอบ) · **Review with…** ให้ agent อีกตัวรีวิวโค้ดแล้วส่งต่อ · ใต้แผนงานมี **✔ Approve plan & go** และ **⚡ แยกแต่ละขั้นเป็นหลาย agent พร้อมกัน** · **Board แบบ Kanban** (To do / Working / Needs you / Review / Done) + บันทึกงานไว้ทำทีหลัง · **Auto PR** เสร็จแล้วเปิด draft PR ให้เอง · แก้ **CLAUDE.md / AGENTS.md** จาก board |
| **Agent เพิ่มเติม** | เพิ่ม **Gemini CLI, Cursor CLI, OpenCode, Copilot CLI, Amp, Aider** และ **Custom agents** (CLI ตัวไหนก็ได้) · ดู **token / ค่าใช้จ่าย** ต่อแชต และ % การใช้ plan ของ Claude / Codex ที่ toolbar (เตือนเมื่อเกิน 90%) · แนบ **รูป** ในข้อความ (วางด้วย ⌘V, ลากไฟล์, 📷 Screenshot) · **Needs you** ขึ้นจริงเมื่อ agent รออนุญาตหรือรอคำตอบ · แท็บ **Files** ดูไฟล์ในสำเนาของ agent · **Automations** ตั้งเวลาให้ agent ทำงานเอง (เช่นอัปเดต dependency ทุกสัปดาห์) พร้อมประวัติการรัน |
| **Linear** | ใส่ API key ใน Settings → Integrations (เก็บใน Keychain) แล้วดู issue ของคุณ / cycle ของทีมใน **Projects → Inbox → Linear** กด **✨ Ask an agent** ให้ agent ทำ issue นั้นบน branch ชื่อเดียวกับใน Linear · รหัส issue อย่าง `ENG-123` ใน commit message กดเปิดได้จาก History |
| **ClickUp** | ใส่ API token ใน Settings → Integrations → ClickUp (เก็บใน Keychain) แล้วดูงานที่ assign ให้คุณใน **Projects → Inbox → ClickUp** (หรือ ⌘K → "ClickUp tasks") กรองตาม space / list / status / คำค้นได้ · **หน้าตาแบบ List view ของ ClickUp**: จัดกลุ่มตามสถานะ (pill สีของสถานะ + จำนวน, ยุบ–ขยายได้ กลุ่ม done/closed ยุบไว้ก่อน) หรือ **Group by** Priority / List / Assignee / None · คอลัมน์ Name · Assignee · Due date · Priority · List เรียงตรงกัน · แต่ละแถวมีวงสถานะ, รหัสงาน, ชื่อ + **tag สี**, จำนวน subtask (subtask เยื้องอยู่ใต้งานแม่), **avatar** ซ้อนกัน, วันครบกำหนดแบบ today / tomorrow / Dec 11 (เลยกำหนดเป็นสีแดง), **ธงความสำคัญ** · คำนำหน้า "[ชื่อโปรเจกต์]" ที่ทุกงานในกลุ่มมีเหมือนกันจะแสดงครั้งเดียวที่หัวกลุ่ม · หน้างานแสดง Space › Folder › List, สถานะ, ผู้รับผิดชอบ, tag, checklist พร้อม progress, subtask, คอมเมนต์ · **ติ๊กงานแล้วส่งให้ AI ทำ**: **Do them one by one** (แชตเดียวทำทีละงานตามลำดับที่ติ๊ก งานที่เหลือรอเป็น Steps ถ้างานไหนพังจะหยุดรอคุณ) หรือ **Start them side by side** (แยกแชต สำเนา และ branch `cu/<id>-<ชื่องาน>` ให้ทุกงานพร้อมกัน) · ครั้งแรกจะถามว่า List นี้อยู่โปรเจกต์ไหนแล้วจำไว้ (ทั้ง space ก็ได้ แก้ได้ใน Settings) · ติ๊กเลือกได้ว่าจะให้ **ย้ายสถานะเป็น "in progress"**, **ติ๊ก checklist ข้อที่ agent บอกว่าทำเสร็จ** และ **คอมเมนต์สรุป** (agent, branch, จำนวนไฟล์ และลิงก์ PR เมื่อเปิด) กลับไปที่ ClickUp · แถบเริ่มงานแบ่งเป็น 2 แถว **When it starts:** เลือก branch ตั้งต้น (ค่าเริ่มต้น `develop` ถ้ามี) + สถานะตอนเริ่ม · **When it's done:** ติ๊ก checklist, **ย้ายไปสถานะ "ready to test"** (เลือกได้ต่อ List ไม่ย้ายถอยหลัง), คอมเมนต์ และ **เปิด Pull Request เข้า [develop ▾]** (Draft หรือพร้อมให้เทสเตอร์) — One by one เปิด PR เดียวหลัง step สุดท้ายผ่าน, Side by side เปิดแชตละ PR, เมื่อเปิด PR แล้วงานทุกงานจึงย้ายสถานะ + คอมเมนต์ลิงก์ PR · งานที่ล้มเหลว/ถูกหยุดจะไม่ถูกย้ายเป็น done · ทุกตัวเลือกจำไว้ (branch/PR ต่อโปรเจกต์ สถานะ done ต่อ List) · หน้างานมี **✨ Ask an agent** · รหัสงาน `CU-…` ใน commit message กดเปิดได้จาก History |
| **Command line** | `foxlayers status / diff / log / agent new / agent list / pr new` สั่ง FoxLayers ที่เปิดอยู่จาก script หรือ AI agent ได้ (`--json`) และ `foxlayers mcp` เป็น MCP server · ติดตั้งคำสั่งลง PATH ได้ใน Settings → Command-line tool |
| **ตั้ง remote ทีหลัง** | repo ที่สร้างในเครื่อง (`git init`) กด **Add remote…** ใน sidebar แล้วใส่ URL หรือเลือก **Create on GitHub** ให้สร้าง repo บน GitHub แล้วผูก + push ให้ในขั้นตอนเดียว คลิกขวาที่ remote เพื่อแก้ชื่อ/URL หรือลบ |
| **คลิกขวาที่ commit** | checkout, สร้าง branch/tag, merge, cherry-pick, revert, reset (soft/mixed/hard), คัดลอก SHA, Create patch…, Bisect |
| **Compare / Browse** | เทียบ branch / tag / commit สองตัว (แบบ PR หรือดูทุกอย่างที่ต่างกัน) เห็นไฟล์ที่เปลี่ยนพร้อม diff และ commit ที่มีแค่ฝั่งเดียว · **Browse files** ดูไฟล์ทั้ง repo ตามที่เป็นใน commit นั้น · คลิกขวาไฟล์ใน commit: **Restore** กลับมาที่ working copy, **Save as…**, **Open** · File history / Blame เริ่มจาก commit ไหนก็ได้ |
| **Custom actions** | เพิ่มคำสั่ง shell ของตัวเองในเมนู commit / ไฟล์ / branch, เมนู Repository และ command palette ใช้ตัวแปร `$REPO $SHA $BRANCH $FILE …` (escape ให้) และ `$PROMPT` ถามค่าก่อนรัน แชร์ในทีมผ่าน `.foxgit.yml` ได้ |
| **บัญชี GitHub (หลาย account)** | กด **Sign in** แล้ววาง Personal Access Token (มีลิงก์สร้าง token ที่ติ๊กสิทธิ์ให้แล้ว) เก็บใน Keychain ของระบบ เพิ่มได้หลาย account และสลับได้จากเมนู account ที่ toolbar push/pull ไป github.com ไม่ต้องใส่รหัสอีก repo ที่ clone จาก account ไหนจะใช้ token ของ account นั้นเสมอ (เปลี่ยนได้ที่คลิกขวา remote → GitHub account) |
| **Clone จาก GitHub** | หน้า **Projects → Remote** แสดง repo ทั้งหมดที่แต่ละ account มีสิทธิ์ (ของตัวเอง, org, ที่เป็น collaborator) แยกกลุ่มตาม account ค้นหาแล้วกด Clone ได้เลย |
| **อื่น ๆ** | Tag, ธีมมืด/สว่าง, หน้าต่าง Log ดู output ของ git, ถาม passphrase/รหัสผ่านผ่านหน้าต่าง, ภาษาไทยแสดงผลได้ |

<p align="center"><img src="docs/screenshots/status.png" width="49%" alt="Changes"> <img src="docs/screenshots/light.png" width="49%" alt="Light theme"></p>
<p align="center"><img src="docs/screenshots/projects.png" width="49%" alt="Projects"></p>
<p align="center"><img src="docs/screenshots/workbench.png" width="98%" alt="Agent chat workbench"></p>

### ปุ่มลัด

| ปุ่ม (macOS ใช้ ⌘ แทน Ctrl) | ทำอะไร |
|---|---|
| `Ctrl + Shift + H / A / G / F / I / U` | Home / AI / Git (Changes) / Search / Tasks / GitHub ของโปรเจกต์ที่เลือก (บน Linux / Windows จะไม่ทำงานตอนกำลังพิมพ์ในช่องข้อความหรือ terminal) |
| `⌘N` (macOS) / `Ctrl + Shift + N` | New workspace (แชต agent ใหม่ในโปรเจกต์นี้) |
| ในหน้าแชต: `Ctrl + Enter` · `Esc` · `Ctrl + L` | ส่งข้อความ · หยุด agent ที่กำลังทำงาน · ไปที่กล่องพิมพ์ |
| ในหน้าแชต: `Ctrl + B` · `Ctrl + Alt + 1…4` | ซ่อน/แสดง inspector · แท็บ Changes / Files / Steps / Info |
| `Ctrl + T` | หน้า Projects (เปิดโปรเจกต์) |
| `Ctrl + W` | ปิดโปรเจกต์ |
| `Ctrl + Tab` / `Ctrl + Shift + Tab` | โปรเจกต์ถัดไป / ก่อนหน้า |
| `Ctrl + 1…8`, `Ctrl + 9` | ไปที่โปรเจกต์ที่ 1–8, โปรเจกต์สุดท้าย |
| `Ctrl + O` | เปิด repository |
| `F5` | รีเฟรช |
| `⌘K` (macOS) / `Ctrl + Shift + P` | Jump bar / Command palette |
| `Ctrl + Shift + F` | ค้นในไฟล์ |
| `Ctrl + ,` | Settings |
| `↑` / `↓` | เลื่อนเลือก commit |
| `Ctrl + Enter` | Commit |
| ดับเบิลคลิก branch / ไฟล์ | Checkout / Stage–Unstage |

### ทำไมถึงเร็ว

- อ่าน history, branch, status และ diff ผ่าน **libgit2** ในโปรเซสเดียวกัน (repo 5,000 commits โหลดพร้อมกราฟใน ~70 ms) และโหลดใน background thread หน้าจอไม่ค้าง
- รายการ commit และ diff วาดเฉพาะแถวที่อยู่บนจอ ลื่นแม้ diff ยาวหลายหมื่นบรรทัด
- GUI วาดด้วย GPU (egui) ไม่ใช่ Electron
- คำสั่งที่เขียนข้อมูล (commit, push, pull, merge …) เรียก `git` ในเครื่อง hooks, GPG signing, SSH key, git-lfs และ credential manager จึงทำงานเหมือนใน Terminal (เปิดจาก Finder/Dock ก็ใช้ PATH เดียวกับ Terminal)

## สำหรับนักพัฒนา

### Build จากซอร์ส

ต้องมี [Rust](https://rustup.rs) 1.95 ขึ้นไป, Git และ C compiler (macOS: `xcode-select --install`, Windows: Visual Studio Build Tools, Ubuntu: `sudo apt install build-essential pkg-config libxkbcommon-dev libgl1-mesa-dev libx11-dev libwayland-dev`)

```bash
cargo run --release                    # เปิดโปรแกรม
cargo run --release -- ~/work/api ~/work/web   # เปิดหลาย repo เป็นแท็บ
cargo test                             # เทสต์ (สร้าง repo ชั่วคราวด้วย git จริง)
scripts/bundle-macos.sh --universal --dmg      # FoxLayers.app + .dmg (macOS)
scripts/demo-repos.sh                  # repo ตัวอย่างใน /tmp สำหรับลองเล่น / ถ่ายภาพหน้าจอ
```

ปล่อยเวอร์ชันใหม่: ดู [docs/RELEASING.md](docs/RELEASING.md) (push tag แล้ว GitHub Actions build ให้ครบทุกระบบ)

### โครงสร้างโค้ด

```
src/
├── main.rs        จุดเริ่มโปรแกรม, หน้าต่าง, icon, crash log, ย้ายข้อมูลจากชื่อเดิม
├── app.rs         state ของแอป, toolbar, dialog, คิวงาน background, ปุ่มลัด, About, เช็กอัปเดต
├── theme.rs       สีและสไตล์ธีมมืด/สว่าง, widget ที่วาดเอง
├── tabs.rs        แถบแท็บ + หน้า Projects + สแกนหา repo
├── views.rs       sidebar, History (กราฟ + คอลัมน์ปรับขนาดได้), File Status, กล่อง commit
├── branchtree.rs  จัด branch เป็นโฟลเดอร์ตาม `/`
├── diffview.rs    ตัวแสดง diff + stage ทีละ hunk/บรรทัด
├── graph.rs       อัลกอริทึมจัดเลนของกราฟ commit
├── git.rs         backend: อ่านด้วย libgit2, เขียนด้วย git CLI
├── github.rs      GitHub API (PR, issue, review, CI), Keychain, credential ให้ git
├── account.rs     หน้าต่าง Sign in, เมนูบัญชี, หน้า Remote
├── hub.rs         โหมด GitHub: PR / issue / review / merge / สร้าง PR / CI
├── conflict.rs    หน้าแก้ conflict ทีละจุด + Continue / Abort
├── runner.rs      ▶ Run: หา script ของโปรเจกต์ แล้วรันใน terminal ด้านล่าง
├── search.rs      โหมดค้นในไฟล์ (git grep)
├── palette.rs     Command palette
├── prform.rs      หน้า Open a pull request: template, เทียบ branch, ข้อความที่ suggest
├── markdown.rs    แสดง Markdown (PR, issue, preview)
├── editor.rs      แก้ไฟล์เร็ว ๆ ในโปรแกรม
├── aicommit.rs    ✨ เขียน commit message ด้วย Claude Code
├── agents.rs      แชต AI agent (Claude Code / Codex / Hermes) ใน git worktree, Board, New chat
├── agents/workbench.rs หน้าแชตแบบ workbench (หัวแชต, บทสนทนา, กล่องพิมพ์, inspector)
├── agent_review.rs แท็บ Changes ของแชต agent (diff + คอมเมนต์ส่งให้ agent)
├── prompts.rs     คำสั่งสำเร็จรูป, model, profiles ของ agent
├── terminal.rs    terminal ในตัว (PTY + vt100)
├── desktop.rs     หา editor / terminal app, แจ้งเตือนของระบบ
├── instance.rs    โหมดหน้าต่างเดียว (ส่งโฟลเดอร์ให้หน้าต่างที่เปิดอยู่)
├── askpass.rs     หน้าต่างถามรหัสผ่านให้ git/ssh
├── shellenv.rs    PATH จาก login shell + ตรวจว่ามี git
└── update.rs      เช็กเวอร์ชันใหม่จาก GitHub Releases
```

อยากเพิ่มคำสั่ง git: เพิ่ม variant ใน `enum Op` (`git.rs`), ใส่คำสั่งใน `Op::run` แล้วเรียก `actions.push(Action::Run(Op::...))` จาก UI

### ข้อจำกัดตอนนี้

- ✨ Write message ต้องมี Claude Code (`claude`) ในเครื่อง
- ไฟล์ที่ conflict, symlink และไฟล์ binary ยัง stage ได้ทั้งไฟล์เท่านั้น (ไฟล์ที่แก้ ไฟล์ใหม่ และไฟล์ที่ลบ stage ทีละบรรทัดได้แล้ว)
- Gemini CLI, Cursor CLI, OpenCode, Copilot CLI, Amp และ Aider เขียนตามเอกสาร ยังไม่ได้ทดสอบกับตัวจริง
- Automations ทำงานเฉพาะตอนที่เปิด FoxLayers อยู่
- ไม่รองรับ bare repository
- repo ของ org จะขึ้นในหน้า Remote เฉพาะเมื่อ token มีสิทธิ์เข้าถึง (fine-grained token: เลือก org เป็น resource owner, classic token ของ org ที่ใช้ SSO: กด Configure SSO → Authorize ที่ token นั้น)

## License

[MIT](LICENSE) · ส่วนประกอบโอเพนซอร์สที่ใช้: [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt) (รวม libgit2 และฟอนต์ที่มากับ egui)
