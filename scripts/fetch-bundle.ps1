<#
.SYNOPSIS
    Загружает только необходимые x64-файлы winws2 из официального репозитория
    bol-van/zapret-win-bundle (закреплённый коммит) и генерирует SHA-256 манифест.
#>
[CmdletBinding()]
param(
    [string]$Repo = "bol-van/zapret-win-bundle",
    [string]$Commit = "12ca9245f2bac518ad412268e1387698f12e89d5",
    [string]$StageDir = "stage",
    [string]$EmbeddedManifestPath = "src-tauri/embedded_manifest.json"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$stageRoot = Join-Path $repoRoot $StageDir
$engineDir = Join-Path $stageRoot "engine"
$thirdPartyDir = Join-Path $stageRoot "third_party/zapret-win-bundle"
$tmpDir = Join-Path $stageRoot "_tmp"
$zipPath = Join-Path $tmpDir "zapret-win-bundle-$Commit.zip"
$extractDir = Join-Path $tmpDir "extracted"
$embeddedOut = Join-Path $repoRoot $EmbeddedManifestPath

$archiveUrl = "https://github.com/$Repo/archive/$Commit.zip"

Write-Host "==> Подготовка каталогов сборки в $stageRoot"
if (Test-Path $stageRoot) {
    Remove-Item -Path $stageRoot -Recurse -Force
}
New-Item -ItemType Directory -Path $engineDir -Force | Out-Null
New-Item -ItemType Directory -Path $thirdPartyDir -Force | Out-Null
New-Item -ItemType Directory -Path $extractDir -Force | Out-Null

Write-Host "==> Скачивание $archiveUrl"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
Invoke-WebRequest -Uri $archiveUrl -OutFile $zipPath -UseBasicParsing

Write-Host "==> Распаковка архива pinned commit $Commit"
Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force

$bundleRoot = Join-Path $extractDir "zapret-win-bundle-$Commit"
if (-not (Test-Path $bundleRoot)) {
    $candidates = @(Get-ChildItem -Path $extractDir -Directory)
    if ($candidates.Count -ne 1) {
        throw "Не удалось определить корневой каталог распакованного zapret-win-bundle"
    }
    $bundleRoot = $candidates[0].FullName
}

$winwsSrc = Join-Path $bundleRoot "zapret-winws"
if (-not (Test-Path $winwsSrc)) {
    throw "В архиве отсутствует каталог zapret-winws"
}

# Строгий белый список обязательных файлов для winws2.exe на Windows 10/11 x64
$requiredRelativeFiles = @(
    "winws2.exe",
    "WinDivert.dll",
    "WinDivert64.sys",
    "cygwin1.dll",
    "lua/zapret-lib.lua",
    "lua/zapret-antidpi.lua",
    "files/quic_initial_www_google_com.bin",
    "files/list-youtube.txt",
    "windivert.filter/windivert_part.discord_media.txt",
    "windivert.filter/windivert_part.stun.txt",
    "windivert.filter/windivert_part.wireguard.txt",
    "windivert.filter/windivert_part.quic_initial_ietf.txt"
)

function Copy-BundleFile {
    param(
        [string]$SourceRoot,
        [string]$DestRoot,
        [string]$RelPath
    )
    $src = Join-Path $SourceRoot ($RelPath -replace '/', '\')
    if (-not (Test-Path -LiteralPath $src -PathType Leaf)) {
        throw "Обязательный файл отсутствует в zapret-win-bundle ($Commit): zapret-winws/$RelPath"
    }
    $dst = Join-Path $DestRoot ($RelPath -replace '/', '\')
    $dstParent = Split-Path -Path $dst -Parent
    if (-not (Test-Path -LiteralPath $dstParent)) {
        New-Item -ItemType Directory -Path $dstParent -Force | Out-Null
    }
    Copy-Item -LiteralPath $src -Destination $dst -Force
}

Write-Host "==> Копирование только необходимых файлов winws2 (x64)"
foreach ($rel in $requiredRelativeFiles) {
    Copy-BundleFile -SourceRoot $winwsSrc -DestRoot $engineDir -RelPath $rel
}

# Локальные бинарные blob-файлы Flowseal для Discord Voice / Discord Media (с проверкой SHA-256)
$flowsealVendorFiles = @(
    @{
        SourceRel      = "vendor/flowseal/ACTIVE_DISCORD_UDP.bin"
        DestRel        = "files/ACTIVE_DISCORD_UDP.bin"
        ExpectedSha256 = "2FE18B3BD20807D36704D0B072092EE49AE84EDCA907A4420AB9A0F0F28FDDCF"
    },
    @{
        SourceRel      = "vendor/flowseal/tls_clienthello_www_google_com.bin"
        DestRel        = "files/tls_clienthello_www_google_com.bin"
        ExpectedSha256 = "936C2BEE4CFB80AA3C426B2DCBCC834B3FBCD1ADB17172959DC569C73A14275C"
    }
)

Write-Host "==> Проверка SHA-256 и копирование blob-файлов Flowseal"
foreach ($item in $flowsealVendorFiles) {
    $src = Join-Path $repoRoot ($item.SourceRel -replace '/', '\')
    if (-not (Test-Path -LiteralPath $src -PathType Leaf)) {
        throw "Обязательный файл Flowseal отсутствует: $($item.SourceRel)"
    }
    $actualSha256 = (Get-FileHash -LiteralPath $src -Algorithm SHA256).Hash.ToUpperInvariant()
    $expectedSha256 = $item.ExpectedSha256.ToUpperInvariant()
    if ($actualSha256 -ne $expectedSha256) {
        throw "Несовпадение SHA-256 для $($item.SourceRel): ожидалось $expectedSha256, получено $actualSha256"
    }
    $dst = Join-Path $engineDir ($item.DestRel -replace '/', '\')
    $dstParent = Split-Path -Path $dst -Parent
    if (-not (Test-Path -LiteralPath $dstParent)) {
        New-Item -ItemType Directory -Path $dstParent -Force | Out-Null
    }
    Copy-Item -LiteralPath $src -Destination $dst -Force
}

# Копируем дополнительные рантайм-DLL Cygwin из корня zapret-winws (если winws2.exe зависит от них)
$extraDlls = Get-ChildItem -Path $winwsSrc -File -Filter "*.dll" | Where-Object {
    $_.Name -ine "WinDivert.dll" -and $_.Name -ine "cygwin1.dll"
}
foreach ($dll in $extraDlls) {
    Copy-Item -LiteralPath $dll.FullName -Destination (Join-Path $engineDir $dll.Name) -Force
}

# Копируем официальный readme.md и лицензии upstream, если они присутствуют
$docCandidates = @(
    (Join-Path $bundleRoot "readme.md"),
    (Join-Path $bundleRoot "LICENSE"),
    (Join-Path $bundleRoot "LICENSE.txt"),
    (Join-Path $bundleRoot "COPYING"),
    (Join-Path $winwsSrc "LICENSE"),
    (Join-Path $winwsSrc "LICENSE.txt")
)
foreach ($doc in $docCandidates) {
    if (Test-Path -LiteralPath $doc -PathType Leaf) {
        $name = Split-Path -Path $doc -Leaf
        Copy-Item -LiteralPath $doc -Destination (Join-Path $thirdPartyDir $name) -Force
    }
}

$sourceNote = @"
Upstream bundle: https://github.com/$Repo
Pinned commit:   $Commit
Archive URL:     $archiveUrl

Source repositories & licenses of bundled components:
- zapret2 (MIT): https://github.com/bol-van/zapret2
- zapret-win-bundle: https://github.com/bol-van/zapret-win-bundle
- WinDivert (LGPLv3 / GPLv2): https://reqrypt.org/windivert.html | https://github.com/basil00/WinDivert
- Cygwin runtime (LGPLv3+ with Cygwin linking exception): https://cygwin.com/licensing.html | https://cygwin.com/git/newlib-cygwin.git
"@

$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
[System.IO.File]::WriteAllText(
    (Join-Path $thirdPartyDir "SOURCE_COMMIT.txt"),
    $sourceNote,
    $utf8NoBom
)

Write-Host "==> Расчёт SHA-256 манифеста целостности engine"
$stagedFiles = Get-ChildItem -Path $engineDir -Recurse -File | Sort-Object FullName
$manifestEntries = [System.Collections.Generic.List[object]]::new()

foreach ($file in $stagedFiles) {
    $rel = $file.FullName.Substring($engineDir.Length).TrimStart('\', '/') -replace '\\', '/'
    $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $manifestEntries.Add([ordered]@{
        path   = $rel
        sha256 = $hash
        size   = [int64]$file.Length
    })
}

$manifestObj = [ordered]@{
    bundle_commit = $Commit
    files         = $manifestEntries
}

$manifestJson = $manifestObj | ConvertTo-Json -Depth 5
[System.IO.File]::WriteAllText(
    (Join-Path $engineDir "manifest.sha256.json"),
    $manifestJson,
    $utf8NoBom
)
[System.IO.File]::WriteAllText(
    $embeddedOut,
    $manifestJson,
    $utf8NoBom
)

Remove-Item -Path $tmpDir -Recurse -Force

Write-Host "==> Готово! Подготовлено файлов движка: $($manifestEntries.Count)"
foreach ($entry in $manifestEntries) {
    Write-Host ("    {0}  {1} ({2} B)" -f $entry.sha256.Substring(0, 16), $entry.path, $entry.size)
}
