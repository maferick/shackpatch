# Builds the program to give away: dist\shackpatch.exe.
#
# A plain "cargo build --release" writes the folder names of whoever builds it into the program.
# This leaves them out, checks that they are gone, and prints the SHA-256.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) { [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR) } else { "$root\target" }
$cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$rustup = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { "$env:USERPROFILE\.rustup" }

# Replaces the flags in .cargo\config.toml, so crt-static is repeated here. The separator allows
# spaces in the folder names.
$flags = @(
    '-Ctarget-feature=+crt-static'
    "--remap-path-prefix=$cargo=cargo"
    "--remap-path-prefix=$rustup=rustup"
    "--remap-path-prefix=$root=shackpatch"
    "--remap-path-prefix=$target=target"
)
$before = $env:CARGO_ENCODED_RUSTFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f
try {
    cargo build --release --locked --manifest-path "$root\Cargo.toml"
    if ($LASTEXITCODE) { throw 'The build failed.' }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $before
}

$exe = "$target\release\shackpatch.exe"
$bytes = [IO.File]::ReadAllBytes($exe)
foreach ($encoding in 'Latin1', 'Unicode', 'Unicode, one byte on') {
    $text = switch ($encoding) {
        'Unicode' { [Text.Encoding]::Unicode.GetString($bytes) }
        'Unicode, one byte on' { [Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1) }
        default { [Text.Encoding]::GetEncoding(28591).GetString($bytes) }
    }
    foreach ($private in '\Users\', '/Users/', $env:USERPROFILE, $root) {
        if ($text.IndexOf($private, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw "The program contains '$private'."
        }
    }
}
New-Item -ItemType Directory -Force "$root\dist" | Out-Null
Copy-Item $exe "$root\dist\shackpatch.exe"
'SHA-256 ' + (Get-FileHash "$root\dist\shackpatch.exe").Hash.ToLower()
