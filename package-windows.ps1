$ErrorActionPreference = "Stop"

$projectDir = $PSScriptRoot
$targetDir  = Join-Path $projectDir "target\release"
$exePath    = Join-Path $targetDir "RY_MangaReader.exe"
$outputDir  = Join-Path $projectDir "dist\windows"
$triplet    = "x64-windows-static-md"

if ([string]::IsNullOrWhiteSpace($env:CMAKE_POLICY_VERSION_MINIMUM)) {
    $env:CMAKE_POLICY_VERSION_MINIMUM = "3.5"
}
if ([string]::IsNullOrWhiteSpace($env:LIBCLANG_PATH) -and
    (Test-Path -LiteralPath "C:\Program Files\LLVM\bin\libclang.dll" -PathType Leaf)) {
    $env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
}

if ([string]::IsNullOrWhiteSpace($env:VCPKG_ROOT)) {
    throw "VCPKG_ROOT is not set. For example: `$env:VCPKG_ROOT = 'C:\vcpkg-ffmpeg7'"
}

# 靜態版 FFmpeg 必須先用 vcpkg 安裝：vcpkg install ffmpeg:x64-windows-static-md
# 七個函式庫都要在，不能只檢查 avcodec.lib
foreach ($name in @("avcodec", "avformat", "avutil", "avfilter", "avdevice", "swscale", "swresample")) {
    $staticLib = Join-Path $env:VCPKG_ROOT "installed\$triplet\lib\$name.lib"
    if (-not (Test-Path -LiteralPath $staticLib -PathType Leaf)) {
        throw "Static FFmpeg library not found: $staticLib`nRun: $env:VCPKG_ROOT\vcpkg install ffmpeg:$triplet"
    }
}

# 使用靜態 triplet；VCPKGRS_DYNAMIC 若存在會讓 vcpkg crate 改回動態連結，所以要清掉
$env:VCPKGRS_TRIPLET = $triplet
Remove-Item Env:VCPKGRS_DYNAMIC -ErrorAction SilentlyContinue

# 編譯器會把原始碼的完整路徑寫進 exe（panic 訊息用），其中含有 Windows 使用者名稱。
# 發布檔不該帶有個人資訊，所以把這些路徑換成中性的名稱。
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE ".rustup" }
# 後面的規則優先，所以範圍最大的使用者資料夾放最前面
$env:CARGO_ENCODED_RUSTFLAGS = @(
    "--remap-path-prefix=$($env:USERPROFILE)=user",
    "--remap-path-prefix=$rustupHome=rustup",
    "--remap-path-prefix=$cargoHome=cargo",
    "--remap-path-prefix=$projectDir=RY_MangaReader"
) -join [char]0x1f
# SDL2 是 C 原始碼，__FILE__ 要用 MSVC 的參數去掉前面的路徑
$previousCflags = $env:CFLAGS
$env:CFLAGS = "$previousCflags /d1trimfile:$cargoHome\".Trim()

Push-Location $projectDir
try {
    & cargo build --release
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed. Packaging stopped."
    }
}
finally {
    Pop-Location
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
    $env:CFLAGS = $previousCflags
}

if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
    throw "Compiled executable not found: $exePath"
}

# 確認 exe 裡沒有使用者資料夾的路徑（正斜線與反斜線、ANSI 與 UTF-16 都檢查）
$exeBytes = [IO.File]::ReadAllBytes($exePath)
$exeText = [Text.Encoding]::GetEncoding(28591).GetString($exeBytes).Replace("`0", "")
foreach ($privatePath in @($env:USERPROFILE, $env:USERPROFILE.Replace('\', '/'))) {
    if ($exeText.IndexOf($privatePath, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
        throw "The executable still contains the user profile path. Packaging stopped."
    }
}

New-Item -ItemType Directory -Force -Path $outputDir | Out-Null
Copy-Item -LiteralPath $exePath -Destination (Join-Path $outputDir "RY_MangaReader.exe") -Force

# 驗證：列出 exe 依賴的 DLL，應該只剩 Windows 系統 DLL（不應再有 av*.dll / SDL2.dll）
$dumpbin = Get-Command dumpbin.exe -ErrorAction SilentlyContinue
if ($dumpbin) {
    Write-Host "---- dependents ----"
    & dumpbin.exe /dependents $exePath | Select-String "\.dll"
    $leftover = & dumpbin.exe /dependents $exePath | Select-String -Pattern "avcodec|avformat|avutil|avdevice|avfilter|swscale|swresample|SDL2"
    if ($leftover) { Write-Warning "Still linked dynamically: $leftover" }
}
else {
    Write-Host "dumpbin not found (open 'x64 Native Tools Command Prompt' to verify dependencies)."
}

# 發布用資料：SHA256 與 FFmpeg 授權佐證
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $outputDir "RY_MangaReader.exe")).Hash.ToLower()
Set-Content -Path (Join-Path $outputDir "SHA256.txt") -Value "$hash  RY_MangaReader.exe"
Write-Host "SHA256: $hash"

# FFmpeg 授權佐證：靜態函式庫 avutil.lib 內含 FFmpeg 編譯時寫入的授權字串與 configure 參數
# （最終的 exe 因為連結器移除未使用的函式而沒有這些字串，所以要從 .lib 讀）
$avutilLib = Join-Path $env:VCPKG_ROOT "installed\$triplet\lib\avutil.lib"
$text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($avutilLib))
$license = [regex]::Matches($text, 'libavutil license: [^\x00]+') | Select-Object -First 1 -ExpandProperty Value
$config  = [regex]::Matches($text, '--toolchain[^\x00]+') | Select-Object -First 1 -ExpandProperty Value
$evidence = Join-Path $outputDir "ffmpeg-license-evidence.txt"
@("FFmpeg library: $avutilLib", "License : $license", "Configure: $config") | Set-Content -Path $evidence
Write-Host "FFmpeg license evidence: $license"
if ($license -notmatch '^libavutil license: LGPL') {
    Write-Warning "FFmpeg is NOT an LGPL build ($license). Do not publish before reading docs/FFmpeg_LICENSING.md."
}
if ($config -match '--enable-gpl|--enable-nonfree|--enable-version3') {
    Write-Warning "FFmpeg configure contains gpl/nonfree/version3: $config"
}

# 建置組態佐證：tools/make-release-windows.ps1 要求這個檔案，但原本沒有腳本產生它。
# 內容取自 vcpkg 建置目錄的 config.h（GPL/version3/nonfree 旗標）與 config.mak（完整 configure 參數），
# 和 make-ffmpeg-source-bundle.ps1 用的是同一份來源。
$releaseBuild = Join-Path $env:VCPKG_ROOT "buildtrees\ffmpeg\$triplet-rel"
$configHeader = Join-Path $releaseBuild "config.h"
$configMak = Join-Path $releaseBuild "ffbuild\config.mak"
if ((Test-Path -LiteralPath $configHeader) -and (Test-Path -LiteralPath $configMak)) {
    $headerText = Get-Content -LiteralPath $configHeader -Raw
    $flags = foreach ($macro in @('CONFIG_GPL', 'CONFIG_VERSION3', 'CONFIG_NONFREE', 'CONFIG_LIBDAV1D')) {
        $m = [regex]::Match($headerText, "(?m)^#define $macro (\d+)")
        if ($m.Success) { "$macro=$($m.Groups[1].Value)" } else { "$macro=NOT FOUND" }
    }
    $configuration = [regex]::Match((Get-Content -LiteralPath $configMak -Raw), '(?m)^FFMPEG_CONFIGURATION=(.*)$').Groups[1].Value
    @("FFmpeg build tree: $releaseBuild", "Triplet: $triplet", "config.h: $($flags -join ', ')", "configure: $configuration") |
        Set-Content -Path (Join-Path $outputDir "ffmpeg-config-evidence.txt")
    if ($flags -notcontains 'CONFIG_GPL=0' -or $flags -notcontains 'CONFIG_VERSION3=0' -or $flags -notcontains 'CONFIG_NONFREE=0') {
        Write-Warning "config.h does not confirm GPL/version3/nonfree are disabled: $($flags -join ', ')"
    }
}
else {
    Write-Warning "FFmpeg build tree not found ($releaseBuild); ffmpeg-config-evidence.txt was not written."
}

Write-Host "Packaging complete: $outputDir\RY_MangaReader.exe"
