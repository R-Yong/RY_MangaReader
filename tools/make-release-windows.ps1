# Create the Windows x64 GitHub Release ZIP from an already prepared build.
# This script intentionally refuses to overwrite prior release output.
param([string]$Version = "")
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $Version) {
    $line = Select-String -Path "Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $line) { throw "無法從 Cargo.toml 讀取版本。" }
    $Version = $line.Matches[0].Groups[1].Value
}
if ($Version -notmatch '^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$') {
    throw "版本字串格式不安全：$Version"
}

$name = "RY_MangaReader-v$Version-windows-x64"
$releaseDir = Join-Path $root "release"
$stage = Join-Path $releaseDir $name
$zip = Join-Path $releaseDir "$name.zip"
$dist = Join-Path $root "dist\windows"
$licenseSource = Join-Path $root "release\license-staging\licenses"
$licenseApproval = Join-Path $root "release\license-staging\RELEASE-LICENSES-APPROVED.txt"
$checksumFile = Join-Path $releaseDir "SHA256SUMS.txt"

$requiredFiles = @(
    (Join-Path $dist "RY_MangaReader.exe"),
    (Join-Path $dist "ffmpeg-license-evidence.txt"),
    (Join-Path $dist "ffmpeg-config-evidence.txt"),
    (Join-Path $root "LICENSE"),
    (Join-Path $root "THIRD_PARTY_NOTICES.md"),
    (Join-Path $root "README.md"),
    (Join-Path $root "release-templates\FFMPEG_SOURCE_OFFER.md"),
    (Join-Path $root "release-templates\README-in-release-zip.txt"),
    (Join-Path $licenseSource "native\FFmpeg-7.1.5\COPYING.LGPLv2.1"),
    (Join-Path $licenseSource "native\FFmpeg-7.1.5\LICENSE.md"),
    (Join-Path $licenseSource "native\SDL2-2.32.10\LICENSE.txt"),
    (Join-Path $licenseSource "native\SDL2-2.32.10\HIDAPI-LICENSE-BSD.txt"),
    (Join-Path $licenseSource "native\SDL2-2.32.10\HIDAPI-LICENSE-OPTIONS.txt"),
    (Join-Path $licenseSource "native\dav1d-1.5.1\COPYING"),
    (Join-Path $licenseSource "native\UnRAR-0.5.8\license.txt"),
    (Join-Path $licenseSource "native\UnRAR-0.5.8\acknow.txt"),
    (Join-Path $licenseSource "fonts\epaint_default_fonts-0.29.1\emoji-icon-font-mit-license.txt"),
    (Join-Path $licenseSource "fonts\epaint_default_fonts-0.29.1\Hack-Regular.txt"),
    (Join-Path $licenseSource "fonts\epaint_default_fonts-0.29.1\OFL.txt"),
    (Join-Path $licenseSource "fonts\epaint_default_fonts-0.29.1\UFL.txt"),
    (Join-Path $licenseSource "rust-crates\egui-video\LICENSE"),
    (Join-Path $licenseSource "rust-crates\ffmpeg-the-third\LICENSE"),
    (Join-Path $licenseSource "rust-crates\ffmpeg-sys-the-third\LICENSE"),
    (Join-Path $licenseSource "rust-crates\registry-originals")
)
foreach ($file in $requiredFiles) {
    if (-not (Test-Path -LiteralPath $file)) { throw "缺少必要的發布或授權材料：$file" }
}

# Cargo inventory is not the same as the final binary license set. An author
# must review applicability and gaps, then create this explicit approval file.
if (-not (Test-Path -LiteralPath $licenseApproval -PathType Leaf)) {
    throw "停止發布：尚無人工核准的 Windows x64 授權審核。完成授權適用性與缺漏核對後，才可建立 release\license-staging\RELEASE-LICENSES-APPROVED.txt。"
}
$approvalText = (Get-Content -LiteralPath $licenseApproval -Raw).Trim()
if ($approvalText -ne "Reviewed Windows x64 release license package: APPROVED") {
    throw "停止發布：授權核准檔內容不符合預期，請完成人工審核後再執行。"
}

if ((Get-Content (Join-Path $dist "ffmpeg-license-evidence.txt") -Raw) -notmatch 'libavutil license: LGPL') {
    throw "FFmpeg 授權佐證不是 LGPL；請先核對 docs\FFmpeg_LICENSING.md，不要發布。"
}
if (Test-Path -LiteralPath $stage) { throw "拒絕覆蓋既有 staging 目錄：$stage" }
if (Test-Path -LiteralPath $zip) { throw "拒絕覆蓋既有 ZIP：$zip" }
if ((Test-Path -LiteralPath $checksumFile) -and
    (Select-String -LiteralPath $checksumFile -SimpleMatch "$name.zip" -Quiet)) {
    throw "Checksum 檔已含此版本的項目；拒絕重複或覆蓋：$checksumFile"
}

New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item -LiteralPath (Join-Path $dist "RY_MangaReader.exe") -Destination $stage
Copy-Item -LiteralPath (Join-Path $root "LICENSE") -Destination $stage
Copy-Item -LiteralPath (Join-Path $root "THIRD_PARTY_NOTICES.md") -Destination $stage
Copy-Item -LiteralPath (Join-Path $root "README.md") -Destination $stage
Copy-Item -LiteralPath (Join-Path $root "release-templates\FFMPEG_SOURCE_OFFER.md") -Destination (Join-Path $stage "FFMPEG.md")
Copy-Item -LiteralPath (Join-Path $root "release-templates\README-in-release-zip.txt") -Destination (Join-Path $stage "請先閱讀.txt")

$licenseDestination = Join-Path $stage "licenses"
New-Item -ItemType Directory -Force -Path $licenseDestination | Out-Null
Copy-Item -Path (Join-Path $licenseSource "*") -Destination $licenseDestination -Recurse -Force

# Preserve the recorded settings while replacing machine-specific vcpkg roots
# in the distributed evidence copy. The local evidence files remain untouched.
$utf8NoBom = New-Object -TypeName System.Text.UTF8Encoding -ArgumentList $false
foreach ($evidenceName in @("ffmpeg-license-evidence.txt", "ffmpeg-config-evidence.txt")) {
    $sourceEvidence = Join-Path $dist $evidenceName
    $destinationEvidence = Join-Path $stage $evidenceName
    $evidenceText = [System.IO.File]::ReadAllText($sourceEvidence)
    $evidenceText = [regex]::Replace($evidenceText, '(?i)[A-Z]:[\\/]+vcpkg-ffmpeg7', '<VCPKG_ROOT>')
    [System.IO.File]::WriteAllText($destinationEvidence, $evidenceText, $utf8NoBom)
}

$exeHash = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $stage "RY_MangaReader.exe")).Hash.ToLower()
[System.IO.File]::WriteAllText((Join-Path $stage "SHA256.txt"), "$exeHash  RY_MangaReader.exe`r`n", $utf8NoBom)

# Windows PowerShell 5.1 的 CreateFromDirectory 會用反斜線當 ZIP 內的路徑分隔，違反 ZIP 規格，
# 其他解壓工具會解出名為「licenses\native\...」的單一檔案。所以逐一加入檔案並改用正斜線。
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [System.IO.Compression.ZipFile]::Open($zip, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    $stageFull = (Resolve-Path -LiteralPath $stage).Path.TrimEnd('\')
    foreach ($file in [System.IO.Directory]::EnumerateFiles($stageFull, "*", [System.IO.SearchOption]::AllDirectories)) {
        $entryName = $file.Substring($stageFull.Length + 1).Replace('\', '/')
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file, $entryName, [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
    }
}
finally {
    $archive.Dispose()
}
$zipHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLower()
$checksumLine = "$zipHash  $name.zip`r`n"
if (Test-Path -LiteralPath $checksumFile) {
    [System.IO.File]::AppendAllText($checksumFile, $checksumLine, $utf8NoBom)
} else {
    [System.IO.File]::WriteAllText($checksumFile, $checksumLine, $utf8NoBom)
}

Write-Host "完成：$zip"
Write-Host "SHA256（zip）：$zipHash"
Write-Host "FFmpeg source bundle 必須另行審核並作為同版本 Release 資產提供。"
