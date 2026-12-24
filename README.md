<div align="center">

# Nox

**Локальная графическая оболочка управления `winws2` (`zapret2` bol-van) для Windows 10/11 x64**

Rust · Tauri 2 · Graphite & Violet Light · Русский интерфейс · MIT

[Скачать релиз](https://github.com/Miha876/Nox/releases) · [Быстрый старт](#быстрый-старт-для-пользователя) · [Стратегии ALT](#стратегии-alt) · [Безопасность](#безопасность) · [Локальная сборка](#локальная-сборка-windows-1011-x64)

</div>

---

**Nox v0.1.0** — компактный настольный клиент для Windows 10/11 x64, который локально запускает и контролирует штатный `winws2.exe` из официального [`bol-van/zapret-win-bundle`](https://github.com/bol-van/zapret-win-bundle). Без телеметрии, без сторонних серверов и без произвольного выполнения shell-команд из интерфейса.

> **Важно (по справке `bol-van`):**
> Nox — это локальная оболочка над `winws2.exe`, а не VPN и не прокси. Для работы драйвера **WinDivert (`WinDivert64.sys`)** требуются права администратора (UAC). Антивирусы и Windows Defender могут реагировать на `WinDivert64.sys` как на инструмент перехвата трафика — подробнее в официальном `readme.md` комплекта `zapret-win-bundle`.

---

## Быстрый старт для пользователя

1. Скачайте установщик `Nox-Setup-0.1.0-x64.exe` и файл контрольной суммы `.sha256` со страницы [**Releases**](https://github.com/Miha876/Nox/releases).
2. При желании проверьте контрольную сумму в PowerShell:
   ```powershell
   Get-FileHash .\Nox-Setup-0.1.0-x64.exe -Algorithm SHA256
   ```
3. Запустите установщик (потребуется подтверждение UAC). Nox устанавливается строго в `C:\Program Files\Nox`; на этапе выбора задач доступна явная галочка **«Добавить в меню Пуск»**.
4. Откройте **Nox**, выберите подходящий профиль **ALT** и нажмите центральный переключатель для запуска `winws2.exe`.
5. При необходимости включите **Автозагрузку** — после явного подтверждения в окне согласия Nox создаст задачу `NoxAutostart` в Планировщике заданий Windows для тихого старта свёрнутым в трей. При отключении опции или удалении программы задача удаляется автоматически.

---

## Возможности v0.1.0

- **Контроль только своего процесса:** прямой запуск `winws2.exe` без `cmd.exe` и консольного окна, привязка к Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), отслеживание PID, времени сессии, кода выхода, ошибок и живого вывода `stdout`/`stderr` в локальном журнале.
- **Системный трей и одиночный экземпляр:** динамическая иконка в трее Windows, быстрое управление питанием и профилями из контекстного меню, сворачивание в трей при закрытии, защита от повторного запуска (`tauri-plugin-single-instance`).
- **Штатные профили WinDivert:** переключение `TCP + QUIC`, `Только TCP` и `Полный` (с `Discord / STUN / WireGuard`), а также опция выделенного штатного списка `files\list-youtube.txt`.
- **Локальная проверка целостности:** встроенная кнопка проверки SHA-256 всех файлов комплекта `engine`.

---

## Стратегии ALT

Базовый профиль **`ALT`** воспроизводит официальный `preset2_example.cmd` из `bol-van/zapret-win-bundle`.
Дополнительные профили **`ALT 2` – `ALT 6`** являются **авторскими вариантами Nox**, собранными исключительно на базе тех же штатных Lua-функций и параметров `winws2` (`fake`, `fakedsplit`, `multidisorder`, `ip_autottl`, `tcp_md5`, `tcp_seq`) без сторонних скриптов и недокументированных флагов:

| Профиль | Происхождение | Краткое описание |
| :--- | :--- | :--- |
| **ALT** | Штатный `preset2_example.cmd` | Официальная стратегия примера (`fake` + `multidisorder` + QUIC) |
| **ALT 2** | Авторский вариант Nox | `fakedsplit` + `tcp_seq=-10000` (без `multidisorder`) |
| **ALT 3** | Авторский вариант Nox | `ip_autottl` + `multidisorder` (без `tcp_md5`) |
| **ALT 4** | Авторский вариант Nox | `tcp_seq=-10000` + `multidisorder` (без `tcp_md5`) |
| **ALT 5** | Авторский вариант Nox | Усиленный `fake` (`repeats=11`, `sni=www.google.com`) для всего TLS |
| **ALT 6** | Авторский вариант Nox | Щадящий режим: `multidisorder` для TLS, минимум `fake`-пакетов |

---

## Безопасность

- **Установка только в `Program Files\Nox`:** установщик запрещает выбор пути вне `Program Files` как в интерфейсе, так и при запуске с параметром `/DIR`.
- **Защита от подмены файлов:** при сборке рассчитываются SHA-256 хеши всех файлов комплекта `winws2` и встраиваются в `Nox.exe`. Перед каждым запуском проверяется путь строго рядом с `Nox.exe`, блокируются символические ссылки и NTFS junction, сверяются SHA-256 и размеры, а также запрещаются посторонние `.exe`/`.dll`/`.sys` в каталоге `engine`.
- **Защита от подмены аргументов:** параметры `winws2.exe` формируются только в Rust из строго типизированных перечислений; `settings.json` валидируется с `deny_unknown_fields`.
- **Безопасный автозапуск:** временный XML-файл задачи с повышенными правами создаётся через `create_new(true)` с уникальным именем только внутри защищённого каталога установки (`Program Files\Nox`) и гарантированно удаляется сразу после регистрации задачи.
- **Минимальные права WebView:** строгий CSP (только локальные ресурсы и Tauri IPC `ipc:` / `http://ipc.localhost`), без shell/fs/http-плагинов.

---

## Локальная сборка (Windows 10/11 x64)

Сборка проекта выполняется **только локально** на Windows 10/11 x64.

Требования: **Rust (stable MSVC)**, **WebView2 Runtime** (встроен в Windows 10/11), **PowerShell 7 (`pwsh`)**, **Inno Setup 6** (`ISCC.exe`).

```powershell
# 1. Запуск модульных тестов и статического анализа
cargo test --manifest-path src-tauri/Cargo.toml
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings

# 2. Загрузка только необходимых x64-файлов официального bol-van/zapret-win-bundle
#    (закреплённый коммит 12ca9245f2bac518ad412268e1387698f12e89d5) и генерация SHA-256 манифеста
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-bundle.ps1

# 3. Release-сборка Nox.exe (с UAC-манифестом и встроенным SHA-256 манифестом)
cargo build --manifest-path src-tauri/Cargo.toml --release

# 4. Сборка установщика Inno Setup -> dist\Nox-Setup-0.1.0-x64.exe
& "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" installer\Nox.iss

# 5. Расчёт SHA-256 контрольной суммы установщика
$f = Get-Item .\dist\Nox-Setup-0.1.0-x64.exe
$h = (Get-FileHash $f.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText("$($f.FullName).sha256", "$h  $($f.Name)`n", [Text.UTF8Encoding]::new($false))
```

---

## Структура проекта

```text
Nox/
├── installer/Nox.iss             # Установщик Inno Setup (русский язык, только Program Files)
├── scripts/fetch-bundle.ps1      # Загрузка нужных x64-файлов pinned commit bol-van/zapret-win-bundle
├── src-tauri/                    # Rust + Tauri 2 бэкенд и модульные тесты
│   ├── build.rs                  # Генерация иконок, UAC-манифест (release), встроенный SHA-256 манифест
│   ├── capabilities/default.json # Минимальные права окна
│   ├── tauri.conf.json           # Конфигурация окна 404×656 и CSP
│   └── src/                      # engine, strategies, integrity, autostart, config, tray, icon_gen
├── ui/                           # Статический интерфейс (index.html, styles.css, app.js)
├── LICENSE                       # MIT для собственного кода Nox
└── THIRD_PARTY_NOTICES.md        # Лицензии и исходники zapret2, WinDivert, Cygwin и библиотек
```

---

## Прозрачность разработки (ИИ-инструменты)

Проект **Nox v0.1.0** разработан с участием ИИ-инструментов:
- **Gemini** — архитектура, реализация Rust/Tauri 2 бэкенда, статического интерфейса по утверждённому макету, скрипта загрузки комплекта и установщика Inno Setup.
- **Codex** — аудит, сборка, тестирование и верификация проекта.

---

## Лицензии и исходники

- Собственный код **Nox**: лицензия **MIT** ([`LICENSE`](LICENSE)).
- Сторонние компоненты комплекта (**zapret2** — MIT, **WinDivert** — LGPLv3 / GPLv2, **Cygwin** — LGPLv3+ с исключением связывания) и ссылки на их официальные исходники указаны в [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
