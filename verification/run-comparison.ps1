$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
$target = Join-Path $project 'target'
$comparison = Join-Path $PSScriptRoot 'comparison/Cargo.toml'

function Find-ZstdBuild([string] $manifest) {
    $messages = & cargo build --locked --release --manifest-path $manifest --target-dir $target --message-format=json |
        ForEach-Object { ConvertFrom-Json -InputObject $_ }
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $zstd = $messages | Where-Object {
        $_.reason -eq 'build-script-executed' -and $_.package_id -like '*#zstd-streaming@*' -and
        $_.linked_libs -contains 'static=zstd_static'
    } | Select-Object -Last 1
    if (-not $zstd) { throw 'Cargo did not report the Zstd static library directory.' }
    return $zstd.out_dir
}

function Set-ZstdMetadata([string] $build, [string] $directory) {
    # On MSVC, upstream CMake installs zstd_static.lib and names it zstd in libzstd.pc.
    $metadata = Get-Content -Raw -LiteralPath (Join-Path $build 'lib/pkgconfig/libzstd.pc')
    New-Item -ItemType Directory -Path $directory -Force | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $directory 'libzstd.pc'), ($metadata -replace '(?<!\S)-lzstd(?!\S)', '-lzstd_static'))
    $env:PKG_CONFIG_PATH = $directory
}

$bootstrap = Find-ZstdBuild (Join-Path $project 'Cargo.toml')
Set-ZstdMetadata $bootstrap (Join-Path $target 'comparison-bootstrap-pkgconfig')

# Cargo can choose a different build directory when the wrapper is a dependency.
# Point pkg-config at the archive used in this build of the comparison binary.
$archive = Find-ZstdBuild $comparison
Set-ZstdMetadata $archive (Join-Path $target 'comparison-pkgconfig')
& cargo run --locked --release --manifest-path $comparison --target-dir $target
exit $LASTEXITCODE
