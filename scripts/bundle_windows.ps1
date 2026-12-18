param(
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$ConPtyDir = ""
)

$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent $PSScriptRoot
$CargoToml = Join-Path $RootDir "Cargo.toml"
$VersionLine = Select-String -Path $CargoToml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
if (-not $VersionLine) {
    throw "Failed to parse version from Cargo.toml"
}
$Version = $VersionLine.Matches[0].Groups[1].Value

$ArchLabel = switch -Wildcard ($Target) {
    "aarch64*" { "aarch64" }
    "x86_64*"  { "x86_64" }
    default    { $Target }
}

Write-Host "[Breso] Building Windows release binary for target: $Target"
cargo build --release --manifest-path $CargoToml --target $Target

$BinPath = Join-Path $RootDir "target\$Target\release\Breso.exe"
if (-not (Test-Path $BinPath)) {
    throw "Expected binary not found at $BinPath"
}

$OutDir = Join-Path $RootDir "target\$Target\release\bundle"
$StageDir = Join-Path $OutDir "Breso"
$ZipPath = Join-Path $OutDir "Breso_${Version}_${ArchLabel}_windows.zip"

if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item $BinPath (Join-Path $StageDir "Breso.exe")
Copy-Item (Join-Path $RootDir "LICENSE") (Join-Path $StageDir "LICENSE")
Copy-Item (Join-Path $RootDir "THIRD_PARTY_NOTICES.md") (Join-Path $StageDir "THIRD_PARTY_NOTICES.md")
Copy-Item (Join-Path $RootDir "README.md") (Join-Path $StageDir "README.md")

# Optional: bundle modern ConPTY (conpty.dll + OpenConsole.exe) alongside Breso.exe when provided
if ($ConPtyDir -and (Test-Path $ConPtyDir)) {
    foreach ($name in @("conpty.dll", "OpenConsole.exe")) {
        $src = Join-Path $ConPtyDir $name
        if (Test-Path $src) {
            Copy-Item $src (Join-Path $StageDir $name)
            Write-Host "[Breso] Bundled modern ConPTY asset: $name"
        }
    }
}

Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -Force
Write-Host "[Breso] Built Windows portable archive: $ZipPath"
Get-Item $BinPath, $ZipPath | Format-Table Name, Length
