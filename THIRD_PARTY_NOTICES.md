# Сторонние компоненты и лицензии (Third-Party Notices)

Собственный исходный код проекта **Nox** (`src-tauri/`, `ui/`, `installer/`, `scripts/`) распространяется под лицензией **MIT** (см. файл [`LICENSE`](LICENSE)).

Скрипт `scripts/fetch-bundle.ps1` берёт движок из [официального комплекта bol-van](https://github.com/bol-van/zapret-win-bundle/tree/12ca9245f2bac518ad412268e1387698f12e89d5).

Правила Discord Voice и Discord Media адаптированы из [Flowseal/zapret-discord-youtube](https://github.com/Flowseal/zapret-discord-youtube/tree/25e5ea9d7ac0938bbfbce8e13537cb15f14d227e). В `vendor/flowseal` находятся два файла данных из этой сборки — `ACTIVE_DISCORD_UDP.bin` и `tls_clienthello_www_google_com.bin`. [Лицензия MIT и сведения об авторах](licenses/Flowseal.txt).

---

## 1. zapret2 (`winws2.exe`, Lua-скрипты, фильтры и списки)

- **Автор:** bol-van
- **Лицензия:** MIT License
- **Исходный код:**
  - <https://github.com/bol-van/zapret2>
  - <https://github.com/bol-van/zapret-win-bundle> (закреплённый коммит `12ca9245f2bac518ad412268e1387698f12e89d5`)
- **Включаемые файлы:** `winws2.exe`, `lua/zapret-lib.lua`, `lua/zapret-antidpi.lua`, `files/quic_initial_www_google_com.bin`, `files/list-youtube.txt`, `windivert.filter/windivert_part.*.txt`, официальный `readme.md`.

---

## 2. WinDivert (`WinDivert.dll`, `WinDivert64.sys`)

- **Автор:** basil00 (reqrypt.org)
- **Лицензия:** Двойная лицензия **GNU LGPL v3** или **GNU GPL v2**
- **Официальный сайт и исходный код:**
  - <https://reqrypt.org/windivert.html>
  - <https://github.com/basil00/WinDivert>
- **Примечание:** Подписанный драйвер `WinDivert64.sys` и библиотека `WinDivert.dll` используются без модификаций из официального `bol-van/zapret-win-bundle`. В соответствии с условиями LGPLv3/GPLv2 вы можете свободно получить исходный код WinDivert по указанным ссылкам и при необходимости заменить библиотеку совместимой версией.

---

## 3. Cygwin Runtime (`cygwin1.dll` и сопутствующие DLL Cygwin)

- **Авторы:** Red Hat, Inc. и участники проекта Cygwin
- **Лицензия:** **GNU LGPL v3+** с исключением связывания Cygwin (Cygwin API Library License)
- **Лицензия и исходный код:**
  - <https://cygwin.com/licensing.html>
  - <https://cygwin.com/git/newlib-cygwin.git>
- **Примечание:** `cygwin1.dll` (и любые необходимые runtime-DLL Cygwin из каталога `zapret-winws/` официального bundle) поставляется без модификаций исключительно как среда выполнения для `winws2.exe`.

---

## 4. Фреймворк и библиотеки сборки Nox

- **Tauri 2** (`tauri`, `tauri-build`, `tauri-plugin-single-instance`) — MIT / Apache-2.0 (<https://github.com/tauri-apps/tauri>)
- **Serde & serde_json** — MIT / Apache-2.0 (<https://github.com/serde-rs/serde>)
- **RustCrypto `sha2`** — MIT / Apache-2.0 (<https://github.com/RustCrypto/hashes>)
- **Chrono** — MIT / Apache-2.0 (<https://github.com/chronotope/chrono>)
- **windows-sys** — MIT / Apache-2.0 (<https://github.com/microsoft/windows-rs>)
- **Inno Setup** — Inno Setup License (<https://jrsoftware.org/isinfo.php>)
