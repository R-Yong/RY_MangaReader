# Assemble the exact FFmpeg source/build materials for the Windows x64 release.
# This script is intentionally not run as part of source/documentation review.
param(
    [string]$VcpkgRoot = "C:\vcpkg-ffmpeg7",
    [string]$Overlay   = "C:\vcpkg-overlay",
    [string]$Version   = "7.1.5",
    [string]$Triplet   = "x64-windows-static-md"
)
$ErrorActionPreference = "Stop"
$utf8NoBom = [Text.UTF8Encoding]::new($false)
function Write-Utf8Text {
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][AllowEmptyString()][string[]]$Lines)
    [IO.File]::WriteAllText($Path, (($Lines -join "`r`n") + "`r`n"), $utf8NoBom)
}
function Copy-DirectoryTreeIncludingHidden {
    param([Parameter(Mandatory)][string]$Source, [Parameter(Mandatory)][string]$Destination)
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    foreach ($directory in [IO.Directory]::EnumerateDirectories($Source, "*", [IO.SearchOption]::AllDirectories)) {
        $relative = $directory.Substring($Source.Length + 1)
        New-Item -ItemType Directory -Force -Path (Join-Path $Destination $relative) | Out-Null
    }
    foreach ($file in [IO.Directory]::EnumerateFiles($Source, "*", [IO.SearchOption]::AllDirectories)) {
        $relative = $file.Substring($Source.Length + 1)
        $destinationFile = Join-Path $Destination $relative
        $destinationParent = Split-Path -Parent $destinationFile
        New-Item -ItemType Directory -Force -Path $destinationParent | Out-Null
        Copy-Item -LiteralPath $file -Destination $destinationFile -Force
    }
}
if ($Version -ne "7.1.5" -or $Triplet -ne "x64-windows-static-md") {
    throw "This release bundle is pinned to FFmpeg 7.1.5 and x64-windows-static-md."
}

$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path $root "release"
$stage = Join-Path $out "ffmpeg-$Version-source-for-RY_MangaReader"
$zip = Join-Path $out "ffmpeg-$Version-source-for-RY_MangaReader.zip"
$sumsFile = Join-Path $out "SHA256SUMS.txt"
$portDir = Join-Path $Overlay "ffmpeg"
if (-not (Test-Path $portDir)) { $portDir = Join-Path $VcpkgRoot "ports\ffmpeg" }
$portFile = Join-Path $portDir "portfile.cmake"
$manifestFile = Join-Path $portDir "vcpkg.json"
$logDir = Join-Path $VcpkgRoot "buildtrees\ffmpeg"
$installed = Join-Path $VcpkgRoot "installed\$Triplet"
$releaseBuild = Join-Path $logDir "$Triplet-rel"
$sourceRoot = Join-Path $logDir "src"
$sourceArchive = Join-Path $VcpkgRoot "downloads\ffmpeg-ffmpeg-n$Version.tar.gz"

foreach ($required in @($portFile, $manifestFile, $sourceArchive, (Join-Path $releaseBuild "config.h"), (Join-Path $releaseBuild "ffbuild\config.mak"), (Join-Path $installed "share\ffmpeg\vcpkg_abi_info.txt"), (Join-Path $logDir "$Triplet.vcpkg_abi_info.txt"), (Join-Path $installed "share\ffmpeg\vcpkg.spdx.json"))) {
    if (-not (Test-Path $required -PathType Leaf)) { throw "Required build input is missing: $required" }
}
$staticLibraries = @("avcodec.lib", "avdevice.lib", "avfilter.lib", "avformat.lib", "avutil.lib", "swresample.lib", "swscale.lib")
foreach ($library in $staticLibraries) {
    $libraryPath = Join-Path $installed "lib\$library"
    if (-not (Test-Path $libraryPath -PathType Leaf)) { throw "Required FFmpeg static library is missing: $libraryPath" }
}

$manifest = Get-Content $manifestFile -Raw | ConvertFrom-Json
if ($manifest.version -ne $Version) { throw "Overlay manifest version '$($manifest.version)' does not match $Version." }
$portText = Get-Content $portFile -Raw
$hashMatch = [regex]::Match($portText, '(?m)^\s*SHA512\s+([0-9a-fA-F]{128})')
if (-not $hashMatch.Success) { throw "Could not reliably read the source archive SHA512 from portfile.cmake." }
$expectedSha512 = $hashMatch.Groups[1].Value.ToLowerInvariant()
$actualSha512 = (Get-FileHash -Algorithm SHA512 $sourceArchive).Hash.ToLowerInvariant()
if ($actualSha512 -ne $expectedSha512) { throw "Cached source archive SHA512 does not match overlay portfile." }

$src = @(Get-ChildItem $sourceRoot -Directory -Filter "n$Version-*.clean")
if ($src.Count -ne 1) { throw "Expected exactly one FFmpeg n$Version .clean source tree; found $($src.Count)." }
$patchedSourceCandidates = @(Get-ChildItem $sourceRoot -Directory | Where-Object { $_.Name -like "n$Version-*" -and $_.Name -notlike "*.clean" })
$patchBlock = [regex]::Match($portText, '(?s)PATCHES\s+(.*?)\)')
if (-not $patchBlock.Success) { throw "Could not read PATCHES list from portfile.cmake." }
$patchNames = @([regex]::Matches($patchBlock.Groups[1].Value, '(?m)^\s*([0-9A-Za-z_.-]+\.patch)') | ForEach-Object { $_.Groups[1].Value })
if ($patchNames.Count -ne 13) { throw "Expected the verified 13-patch FFmpeg port list; found $($patchNames.Count)." }
foreach ($patchName in $patchNames) {
    if (-not (Test-Path (Join-Path $portDir $patchName) -PathType Leaf)) { throw "Referenced patch is missing: $patchName" }
}
$releaseBuildLogs = @("build-$Triplet-rel-config.log", "build-$Triplet-rel-out.log", "build-$Triplet-rel-err.log") | ForEach-Object { Join-Path $logDir $_ }
foreach ($logPath in $releaseBuildLogs) {
    if (-not (Test-Path $logPath -PathType Leaf)) { throw "Required Release build log is missing: $logPath" }
}
if ((Get-Item $releaseBuildLogs[0]).Length -eq 0 -or (Get-Item $releaseBuildLogs[1]).Length -eq 0) {
    throw "Release configure/build output logs are empty."
}
$patchLogStatuses = for ($i = 0; $i -lt $patchNames.Count; $i++) {
    $patchErrLog = Join-Path $logDir "patch-$Triplet-$i-err.log"
    $patchOutLog = Join-Path $logDir "patch-$Triplet-$i-out.log"
    $patchLogLabel = "err=$(Split-Path -Leaf $patchErrLog); out=$(Split-Path -Leaf $patchOutLog)"
    if (-not (Test-Path $patchErrLog -PathType Leaf) -or -not (Test-Path $patchOutLog -PathType Leaf)) {
        [PSCustomObject]@{ Name = $patchNames[$i]; Log = $patchLogLabel; Status = "NOT VERIFIED" }
        continue
    }
    $patchErrText = [IO.File]::ReadAllText($patchErrLog)
    $patchOutText = [IO.File]::ReadAllText($patchOutLog)
    $patchLogText = $patchErrText + "`r`n" + $patchOutText
    $hasSuccess = [regex]::IsMatch($patchLogText, '(?im)^Applied patch .+ cleanly\.[ \t]*\r?$')
    $hasFailure = [regex]::IsMatch($patchLogText, '(?im)^.*(?:\bFAILED\b|patch:\s*\*\*\*\*|patch failed|failed to apply|malformed patch|can''t find file to patch|no file to patch).*\r?$')
    if ($hasSuccess -and -not $hasFailure) {
        [PSCustomObject]@{ Name = $patchNames[$i]; Log = $patchLogLabel; Status = "BUILD_LOG_CONFIRMED_APPLIED" }
    } else {
        [PSCustomObject]@{ Name = $patchNames[$i]; Log = $patchLogLabel; Status = "NOT VERIFIED" }
    }
}

# Never replace an existing bundle, stage directory, or checksum list.
if (Test-Path $stage) { throw "Stage already exists; move/review it manually before generating a bundle: $stage" }
if (Test-Path $zip) { throw "ZIP already exists; move/review it manually before generating a bundle: $zip" }
if (Test-Path $sumsFile) { throw "Existing SHA256SUMS.txt must be reviewed/merged manually; no append performed." }
New-Item -ItemType Directory -Force -Path $out | Out-Null
New-Item -ItemType Directory -Force -Path $stage | Out-Null
try {
    $sourceOut = Join-Path $stage "ffmpeg-source-clean"
    Copy-DirectoryTreeIncludingHidden -Source $src[0].FullName -Destination $sourceOut
    New-Item -ItemType Directory -Force -Path (Join-Path $stage "upstream-source") | Out-Null
    Copy-Item $sourceArchive (Join-Path $stage "upstream-source\ffmpeg-ffmpeg-n$Version.tar.gz")

    # Keep the complete overlay port and distinguish portfile references from build-log evidence.
    New-Item -ItemType Directory -Force -Path (Join-Path $stage "vcpkg-overlay") | Out-Null
    Copy-DirectoryTreeIncludingHidden -Source $portDir -Destination (Join-Path $stage "vcpkg-overlay\ffmpeg")
    $patchRecords = foreach ($status in $patchLogStatuses) {
        $patchName = $status.Name
        $patchPath = Join-Path $portDir $patchName
        "REFERENCED_BY_PORTFILE`t$patchName`t$((Get-FileHash -Algorithm SHA256 $patchPath).Hash.ToLowerInvariant())"
        "$($status.Status)`t$patchName`t$($status.Log)"
    }
    $allPatchNames = @(Get-ChildItem $portDir -Filter "*.patch" -File | Select-Object -ExpandProperty Name)
    $unreferenced = @($allPatchNames | Where-Object { $_ -notin $patchNames })
    $patchRecords = @($patchRecords)
    if ($unreferenced.Count -gt 0) {
        $patchRecords += @($unreferenced | ForEach-Object { "NOT REFERENCED_BY_PORTFILE`t$_" })
    }
    Write-Utf8Text (Join-Path $stage "PATCHES-APPLIED.tsv") $patchRecords
    if ($patchLogStatuses.Status -contains "NOT VERIFIED") {
        throw "One or more patches are NOT VERIFIED in the numbered patch logs; the source bundle will not be created. See PATCHES-APPLIED.tsv."
    }

    New-Item -ItemType Directory -Force -Path (Join-Path $stage "build-config\release") | Out-Null
    Copy-Item (Join-Path $releaseBuild "config.h") (Join-Path $stage "build-config\release\config.h")
    Copy-Item (Join-Path $releaseBuild "ffbuild\config.mak") (Join-Path $stage "build-config\release\config.mak")
    $configText = [IO.File]::ReadAllText((Join-Path $releaseBuild "ffbuild\config.mak"))
    $configurationMatch = [regex]::Match($configText, '(?m)^FFMPEG_CONFIGURATION=(.*)$')
    if (-not $configurationMatch.Success) { throw "FFMPEG_CONFIGURATION is missing from release ffbuild/config.mak." }
    Write-Utf8Text (Join-Path $stage "CONFIGURE.txt") @($configurationMatch.Groups[1].Value)

    Copy-Item (Join-Path $stage "ffmpeg-source-clean\LICENSE.md") (Join-Path $stage "LICENSE.md")
    Copy-Item (Join-Path $stage "ffmpeg-source-clean\COPYING.LGPLv2.1") (Join-Path $stage "COPYING.LGPLv2.1")
    Copy-Item (Join-Path $installed "share\ffmpeg\vcpkg_abi_info.txt") (Join-Path $stage "vcpkg-abi-installed.txt")
    Copy-Item (Join-Path $logDir "$Triplet.vcpkg_abi_info.txt") (Join-Path $stage "vcpkg-abi-buildtree.txt")
    Copy-Item (Join-Path $installed "share\ffmpeg\vcpkg.spdx.json") (Join-Path $stage "vcpkg-ffmpeg.spdx.json")

    # From v2.1.0 FFmpeg is configured with --enable-libdav1d and links dav1d statically (BSD-2-Clause).
    # BSD-2-Clause needs no source offer, but a rebuild needs the same dav1d, so ship its license and vcpkg version data.
    $dav1dShare = Join-Path $installed "share\dav1d"
    if (Test-Path -LiteralPath (Join-Path $dav1dShare "copyright")) {
        New-Item -ItemType Directory -Force -Path (Join-Path $stage "dav1d") | Out-Null
        Copy-Item (Join-Path $dav1dShare "copyright") (Join-Path $stage "dav1d\COPYING")
        foreach ($name in @("vcpkg.spdx.json", "vcpkg_abi_info.txt")) {
            $file = Join-Path $dav1dShare $name
            if (Test-Path -LiteralPath $file) { Copy-Item $file (Join-Path $stage "dav1d\$name") }
        }
    }

    $tripletPattern = [regex]::Escape($Triplet)
    $buildLogs = @(Get-ChildItem $logDir -File | Where-Object {
        ($_.Name -match "^build-$tripletPattern-rel-" -or
         $_.Name -match "^patch-$tripletPattern-" -or
         $_.Name -match "^cmake-get-vars_.*$tripletPattern-rel")
    })
    New-Item -ItemType Directory -Force -Path (Join-Path $stage "build-logs") | Out-Null
    $buildLogs | ForEach-Object { Copy-Item $_.FullName (Join-Path $stage "build-logs\$($_.Name)") }

    $configHeader = Get-Content (Join-Path $releaseBuild "config.h") -Raw
    foreach ($macro in @('CONFIG_GPL', 'CONFIG_VERSION3', 'CONFIG_NONFREE')) {
        if ($configHeader -notmatch "(?m)^#define $macro 0\s*$") { throw "Expected $macro=0 evidence is missing from release config.h." }
    }
    $libraryText = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes((Join-Path $installed "lib\avutil.lib")))
    $licenseMatch = [regex]::Match($libraryText, 'libavutil license: [^\x00]+')
    $configureMatch = [regex]::Match($libraryText, '--toolchain[^\x00]+')
    if (-not $licenseMatch.Success -or $licenseMatch.Value -notmatch 'LGPL version 2\.1 or later') { throw "Installed avutil.lib does not provide the expected LGPL 2.1-or-later evidence." }
    if (-not $configureMatch.Success) { throw "Installed avutil.lib does not contain configure evidence." }
    Write-Utf8Text (Join-Path $stage "FFMPEG-BUILD-EVIDENCE.txt") @("Version: $Version", "Triplet: $Triplet", "Library license evidence: $($licenseMatch.Value)", "Static libraries: $($staticLibraries -join ', ')", "config.h confirms CONFIG_GPL=0, CONFIG_VERSION3=0, CONFIG_NONFREE=0")
    Write-Utf8Text (Join-Path $stage "LINKED-LIBRARY-CONFIGURE-EVIDENCE.txt") @($configureMatch.Value)

    $vcpkgCommit = "NOT RECORDED: vcpkg revision was not available to this bundle generation."
    $gitCommand = Get-Command git -ErrorAction SilentlyContinue
    if ($gitCommand) {
        try { $vcpkgCommit = (& $gitCommand.Source -C $VcpkgRoot rev-parse HEAD 2>$null | Select-Object -First 1).Trim() } catch { }
    }
    if ([string]::IsNullOrWhiteSpace($vcpkgCommit)) { $vcpkgCommit = "NOT RECORDED: vcpkg revision could not be queried." }
    $toolLines = foreach ($tool in @(@("vcpkg", (Join-Path $VcpkgRoot "vcpkg.exe")), @("cmake", "cmake"), @("nasm", "nasm"), @("cl", "cl"), @("rustc", "rustc"), @("cargo", "cargo"))) {
        $command = Get-Command $tool[1] -ErrorAction SilentlyContinue
        if (-not $command) { "$($tool[0]): NOT AVAILABLE"; continue }
        try {
            $versionLine = if ($tool[0] -eq "vcpkg") { (& $command.Source version 2>&1 | Select-Object -First 1) } elseif ($tool[0] -eq "cl") { (& $command.Source /Bv 2>&1 | Select-Object -First 1) } elseif ($tool[0] -eq "nasm") { (& $command.Source -v 2>&1 | Select-Object -First 1) } else { (& $command.Source --version 2>&1 | Select-Object -First 1) }
            "$($tool[0]): $versionLine"
        } catch { "$($tool[0]): VERSION QUERY FAILED" }
    }
    $sourceTreeStatus = if ($patchedSourceCandidates.Count -gt 0) { "Patched source candidate present: $($patchedSourceCandidates.Name -join ', '); contents not independently verified." } else { "No patched source tree found; included source is the .clean tree plus overlay patches." }
    Write-Utf8Text (Join-Path $stage "BUILD-INFO.txt") (@("FFmpeg version: $Version", "FFmpeg tag: n$Version", "Source archive SHA512: $actualSha512", "Triplet: $Triplet", "vcpkg revision: $vcpkgCommit", "Source tree: $($src[0].Name)", $sourceTreeStatus, "ABI info: see vcpkg-abi-installed.txt", "", "Tool versions observed at bundle generation:") + @($toolLines))

    $rebuildLines = @'
# Rebuild notes (Windows x64)

This material is pinned to FFmpeg 7.1.5 (n7.1.5) and vcpkg triplet x64-windows-static-md. It is not a claim that an independent rebuild or application relink has been validated.

1. Use the vcpkg revision recorded in BUILD-INFO.txt, the included complete overlay port, and the matching Windows MSVC toolchain. If the revision or a required tool version is marked NOT RECORDED/NOT AVAILABLE, that input still needs to be recovered from the original build environment.
2. Use the included FFmpeg source archive and verify its SHA512 against BUILD-INFO.txt and the portfile. `ffmpeg-source-clean` is the extracted clean source tree; apply the 13 portfile-referenced patches with the included overlay/vcpkg workflow. The numbered patch logs show which applications were confirmed during the recorded build.
3. Install/build only ffmpeg[dav1d]:x64-windows-static-md through that overlay (dav1d version and license: see the dav1d folder). Do not substitute another triplet or FFmpeg version. Preserve generated config.h, ffbuild/config.mak, complete configure output, logs, and ABI data for comparison.
4. Rebuild the application from the matching RY MangaReader source tag and Cargo.lock, pointing its FFmpeg build/link configuration to the resulting libraries.
5. Test the resulting executable and confirm its FFmpeg runtime version, static-library configuration, GPL/version3/nonfree flags, and runtime behavior.

The release publisher must replace this note with precise, verified commands and results when the independent rebuild has been performed.
'@ -split "`r?`n"
    Write-Utf8Text -Path (Join-Path $stage "REBUILD-WINDOWS.md") -Lines $rebuildLines

    # Save a deterministic inventory for review before publication.
    $inventoryLines = @([IO.Directory]::EnumerateFiles($stage, "*", [IO.SearchOption]::AllDirectories) | ForEach-Object {
        "{0}  {1}" -f (Get-FileHash -Algorithm SHA256 $_).Hash.ToLowerInvariant(), $_.Substring($stage.Length + 1)
    })
    Write-Utf8Text -Path (Join-Path $stage "SHA256SUMS.txt") -Lines $inventoryLines
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($file in [IO.Directory]::EnumerateFiles($stage, "*", [IO.SearchOption]::AllDirectories)) {
            $entryName = $file.Substring($stage.Length + 1).Replace('\', '/')
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file, $entryName, [IO.Compression.CompressionLevel]::Optimal) | Out-Null
        }
    } finally { $archive.Dispose() }
    $zipHash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
    Write-Utf8Text $sumsFile @("$zipHash  $(Split-Path -Leaf $zip)")
    Write-Host "Created: $zip"
} catch {
    # Preserve the failed stage for inspection; do not delete or overwrite evidence.
    throw
}
