$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not $IsWindows) {
    throw '请在原生 Windows x64 环境中运行此脚本。'
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$manifest = Get-Content (Join-Path $repoRoot 'Cargo.toml') -Raw
$version = [regex]::Match($manifest, '(?m)^version = "([^"]+)"').Groups[1].Value
$productVersion = ($version -split '[-+]')[0] + '.0'
$rustTarget = 'x86_64-pc-windows-msvc'

$rustVersion = & rustc -vV
if ($LASTEXITCODE -ne 0) { throw '无法读取 Rust 工具链信息。' }
if ($rustVersion -notcontains "host: $rustTarget") {
    throw '请安装并启用 x86_64-pc-windows-msvc Rust 工具链。'
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path $vswhere -PathType Leaf)) { throw '未找到 vswhere.exe；请安装 Visual Studio C++ Build Tools。' }
$dumpbin = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
    -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' | Select-Object -First 1
if ($LASTEXITCODE -ne 0 -or -not $dumpbin) { throw '未找到用于检查 exe 依赖的 dumpbin.exe。' }

$nsisCompiler = Get-Command makensis.exe -ErrorAction SilentlyContinue
if (-not $nsisCompiler) {
    $nsisPath = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'
    $nsisCompiler = Get-Command $nsisPath -ErrorAction SilentlyContinue
}
if (-not $nsisCompiler) { throw '未找到 makensis.exe；请安装 NSIS。' }

if (-not $env:GPUI_FXC_PATH) {
    $sdkRoot = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    $shaderCompiler = Get-ChildItem "$sdkRoot\*\x64\fxc.exe" |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $shaderCompiler) { throw '未找到 fxc.exe；请安装 Windows SDK。' }
    $env:GPUI_FXC_PATH = $shaderCompiler.FullName
}
if (-not (Test-Path $env:GPUI_FXC_PATH -PathType Leaf)) {
    throw "着色器编译器不存在：$env:GPUI_FXC_PATH"
}

$previousRustFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
Push-Location $repoRoot
try {
    New-Item -ItemType Directory -Path 'dist' -Force | Out-Null
    # 免安装版要能在未安装 VC++ 可再发行组件的机器上直接启动。
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "$previousRustFlags -C target-feature=+crt-static".Trim()
    & cargo build --release --locked --target $rustTarget
    if ($LASTEXITCODE -ne 0) { throw 'Windows release 构建失败。' }

    $binaryPath = Join-Path $repoRoot "target\$rustTarget\release\velora.exe"
    $binaryBytes = [System.IO.File]::ReadAllBytes($binaryPath)
    if ($binaryBytes.Length -lt 64 -or [BitConverter]::ToUInt16($binaryBytes, 0) -ne 0x5A4D) {
        throw '产物缺少有效的 DOS 文件头。'
    }
    $peOffset = [BitConverter]::ToInt32($binaryBytes, 0x3C)
    if ($peOffset -lt 0 -or $peOffset -gt $binaryBytes.Length - 26 -or
        [BitConverter]::ToUInt32($binaryBytes, $peOffset) -ne 0x00004550 -or
        [BitConverter]::ToUInt16($binaryBytes, $peOffset + 4) -ne 0x8664 -or
        [BitConverter]::ToUInt16($binaryBytes, $peOffset + 24) -ne 0x020B) {
        throw '产物不是 Windows x64 PE32+ 可执行文件。'
    }
    # Common-Controls v6 是加载器硬依赖，缺失会使应用在启动时失败。
    if (-not [System.Text.Encoding]::ASCII.GetString($binaryBytes).Contains('Microsoft.Windows.Common-Controls')) {
        throw 'exe 未嵌入 Common-Controls manifest，拒绝打包。'
    }
    $imports = & $dumpbin /DEPENDENTS $binaryPath
    if ($LASTEXITCODE -ne 0) { throw '无法读取 exe 的 DLL 导入表。' }
    $runtimeImports = $imports | Where-Object { $_ -match '^\s*(?:vcruntime|msvcp|concrt)\d[\w]*\.dll\s*$' }
    if ($runtimeImports) {
        throw "exe 仍依赖 VC++ 可再发行 DLL，请检查静态 CRT 编译选项：$($runtimeImports -join ', ')"
    }

    $env:VELORA_NSIS_COMPILER = $nsisCompiler.Source
    $notices = Join-Path $repoRoot 'target\package-notices'
    & python scripts/package-provenance.py prepare $notices $binaryPath
    if ($LASTEXITCODE -ne 0) { throw '构建输入与归属清单生成失败。' }
    & $nsisCompiler.Source /INPUTCHARSET UTF8 "/DVELORA_VERSION=$version" "/DVELORA_PRODUCT_VERSION=$productVersion" `
        "/DREPO_ROOT=$repoRoot" "/DVELORA_BINARY=$binaryPath" scripts/package-windows.nsi
    if ($LASTEXITCODE -ne 0) { throw 'NSIS 打包失败。' }

    $packagePath = Join-Path $repoRoot "dist\velora-$version-windows-x64-setup.exe"
    if ((Get-Item $packagePath).Length -eq 0) { throw '安装包为空。' }
    $portablePath = Join-Path $repoRoot "dist\velora-$version-windows-x64-portable.zip"
    & python scripts/package-provenance.py windows-zip $portablePath $binaryPath $notices
    if ($LASTEXITCODE -ne 0) { throw '免安装 ZIP 打包失败。' }
    Write-Host "已生成：$packagePath"
    Write-Host "已生成：$portablePath"
}
finally {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $previousRustFlags
    Pop-Location
}
