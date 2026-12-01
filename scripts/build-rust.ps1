param(
    [ValidateSet('check', 'test', 'clippy', 'debug', 'release')]
    [string]$Mode = 'release',
    [string]$LlvmBin = '',
    [string]$FxcPath = ''
)
$ErrorActionPreference = 'Stop'
$workspaceRoot = Split-Path -Parent $PSScriptRoot
Push-Location $workspaceRoot
try {
    $rustupRoot = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
    $rustBin = Join-Path $rustupRoot 'toolchains\stable-x86_64-pc-windows-msvc\bin'
    $cargoExe = Join-Path $rustBin 'cargo.exe'
    if (-not (Test-Path -LiteralPath $cargoExe)) { $cargoExe = (Get-Command cargo.exe).Source }
    $sdkRoot = Join-Path $workspaceRoot '.xwin'
    if ($FxcPath) { $env:GPUI_FXC_PATH = $FxcPath }
    elseif (-not $env:GPUI_FXC_PATH) {
        $localFxc = Join-Path $workspaceRoot '.tools\windows-sdk\fxc\fxc.exe'
        if (Test-Path -LiteralPath $localFxc) { $env:GPUI_FXC_PATH = $localFxc }
    }
    if (Test-Path -LiteralPath $sdkRoot) {
        if (-not $LlvmBin) {
            $clang = Get-Command clang-cl.exe -ErrorAction SilentlyContinue
            if ($clang) { $LlvmBin = Split-Path -Parent $clang.Source }
            else {
                $llvmLib = [Environment]::GetEnvironmentVariable('LLVM_LIB_DIR', 'User')
                if ($llvmLib) { $LlvmBin = Join-Path (Split-Path -Parent $llvmLib) 'bin' }
            }
        }
        if (-not (Test-Path -LiteralPath (Join-Path $LlvmBin 'clang-cl.exe'))) {
            throw 'GPUI needs a C++ compiler. Install Visual Studio Build Tools or pass -LlvmBin with clang-cl/llvm-rc/llvm-lib.'
        }
        $env:RUSTC = Join-Path $rustBin 'rustc.exe'
        $env:RUSTDOC = Join-Path $rustBin 'rustdoc.exe'
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = (Resolve-Path -LiteralPath (Join-Path $rustBin '..\lib\rustlib\x86_64-pc-windows-msvc\bin\rust-lld.exe')).Path
        $env:LIB = "$sdkRoot\crt\lib\x86_64;$sdkRoot\sdk\lib\um\x86_64;$sdkRoot\sdk\lib\ucrt\x86_64"
        $env:INCLUDE = "$sdkRoot\crt\include;$sdkRoot\sdk\include\ucrt;$sdkRoot\sdk\include\shared;$sdkRoot\sdk\include\um"
        $env:CC = Join-Path $LlvmBin 'clang-cl.exe'
        $env:CXX = $env:CC
        $env:AR = Join-Path $LlvmBin 'llvm-lib.exe'
        $env:RC = Join-Path $LlvmBin 'llvm-rc.exe'
        $env:PATH = "$LlvmBin;$env:PATH"
    }
    $arguments = switch ($Mode) {
        'check' { @('check', '--target', 'x86_64-pc-windows-msvc', '--all-targets') }
        'test' { @('test', '--target', 'x86_64-pc-windows-msvc', '--all-targets') }
        'clippy' { @('clippy', '--target', 'x86_64-pc-windows-msvc', '--all-targets', '--', '-D', 'warnings') }
        'release' { @('build', '--release', '--target', 'x86_64-pc-windows-msvc') }
        'debug' { @('build', '--target', 'x86_64-pc-windows-msvc') }
    }
    & $cargoExe @arguments
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if ($Mode -eq 'release') {
        $artifactRoot = Join-Path $workspaceRoot 'artifacts\rust'
        New-Item -ItemType Directory -Force -Path $artifactRoot | Out-Null
        Copy-Item -LiteralPath 'target\x86_64-pc-windows-msvc\release\parallel-dev.exe' -Destination (Join-Path $artifactRoot 'ParallelDev.exe') -Force
        Copy-Item -LiteralPath 'target\x86_64-pc-windows-msvc\release\parallel-dev-cache.exe' -Destination $artifactRoot -Force
    }
} finally { Pop-Location }
