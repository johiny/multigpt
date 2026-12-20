param([switch]$Offline)

$ErrorActionPreference = "Stop"
Push-Location $PSScriptRoot
try {
    if ((rustc -vV) -notcontains "host: x86_64-pc-windows-msvc") {
        throw "Use the Windows x64 MSVC Rust toolchain."
    }
    $config = Get-Content -LiteralPath "app/src-tauri/tauri.conf.json" -Raw | ConvertFrom-Json
    $version = $config.version
    $options = @("build", "--locked", "--profile", "portable", "--features", "portable", "-p", "multigpt")
    if ($Offline) { $options += "--offline" }
    & cargo @options
    if ($LASTEXITCODE -ne 0) { throw "Portable build failed." }

    $binary = Get-Item -LiteralPath "target/portable/multigpt.exe"
    if ($binary.VersionInfo.FileVersion -ne $version) { throw "Executable version mismatch." }
    $output = New-Item -ItemType Directory -Path "target/dist" -Force
    $name = "MultiGPT-$version-windows-x64-portable.zip"
    $path = Join-Path $output.FullName $name
    $temporary = Join-Path $output.FullName ([guid]::NewGuid().ToString() + ".zip")
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::Open($temporary, "Create")
    try {
        $files = @{
            "multigpt.exe" = $binary.FullName
            "LEEME.txt" = (Get-Item -LiteralPath "docs/portable.txt").FullName
            "LICENSE" = (Get-Item -LiteralPath "LICENSE").FullName
        }
        foreach ($entry in $files.GetEnumerator()) {
            [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $entry.Value, $entry.Key)
        }
    } finally {
        $zip.Dispose()
    }
    Move-Item -LiteralPath $temporary -Destination $path -Force
    $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "$path.sha256" -Value "$hash  $name" -Encoding ascii
    Write-Output $path
} finally {
    Pop-Location
}
