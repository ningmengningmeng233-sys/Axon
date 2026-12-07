<#
.SYNOPSIS
    同步本地 tokscale.exe 到灵桥便携发布目录（严禁提交 31MB 二进制文件至 git）。

.DESCRIPTION
    按优先级定位本机已安装的 tokscale.exe 并复制到 release-portable/bin/tokscale.exe，
    让灵桥小球 v2 无需额外配置即可直接完成全机 40+ AI 客户端用量扫描。
    也可通过 -SourcePath 手动指定 tokscale.exe 路径，或使用 -TargetDir 指定目标目录。

.EXAMPLE
    .\scripts\setup_tokscale.ps1
    .\scripts\setup_tokscale.ps1 -SourcePath "D:\tools\tokscale.exe"
#>
param(
    [string]$SourcePath = "",
    [string]$TargetDir = ""
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($TargetDir)) {
    $TargetDir = Join-Path $RepoRoot "release-portable\bin"
}

$Candidates = @()
if (-not [string]::IsNullOrWhiteSpace($SourcePath)) {
    $Candidates += $SourcePath
}
if (-not [string]::IsNullOrWhiteSpace($env:TOKSCALE_BIN)) {
    $Candidates += $env:TOKSCALE_BIN
}
if (-not [string]::IsNullOrWhiteSpace($env:TOKSCALE_PATH)) {
    $Candidates += $env:TOKSCALE_PATH
}

$Candidates += @(
    (Join-Path $env:LOCALAPPDATA "Programs\Token Monitor\resources\app.asar.unpacked\node_modules\@tokscale\cli-win32-x64-msvc\bin\tokscale.exe"),
    (Join-Path $env:ProgramFiles "Token Monitor\resources\app.asar.unpacked\node_modules\@tokscale\cli-win32-x64-msvc\bin\tokscale.exe"),
    (Join-Path $env:APPDATA "npm\node_modules\@tokscale\cli-win32-x64-msvc\bin\tokscale.exe"),
    (Join-Path $env:LOCALAPPDATA "LingoBall-v2\bin\tokscale.exe"),
    (Join-Path $RepoRoot "src-tauri\target\release\bin\tokscale.exe")
)

$CmdInPath = Get-Command tokscale.exe -ErrorAction SilentlyContinue
if ($CmdInPath -and $CmdInPath.Source) {
    $Candidates += $CmdInPath.Source
}

$Resolved = $null
foreach ($PathCandidate in $Candidates) {
    if ($PathCandidate -and (Test-Path -LiteralPath $PathCandidate -PathType Leaf)) {
        $Resolved = (Resolve-Path -LiteralPath $PathCandidate).Path
        break
    }
}

if (-not $Resolved) {
    Write-Error @"
未找到 tokscale.exe！
可通过以下任一方式获取：
  1. npm i -g tokscale 或下载 @tokscale/cli-win32-x64-msvc
  2. 使用 -SourcePath 参数显式指定本机 tokscale.exe 路径
注意：tokscale.exe 体积约 31 MB，请勿将其提交至 git 仓库。
"@
    exit 1
}

New-Item -ItemType Directory -Force -Path $TargetDir | Out-Null
$DestPath = Join-Path $TargetDir "tokscale.exe"
Copy-Item -LiteralPath $Resolved -Destination $DestPath -Force

$Ver = & $DestPath --version 2>&1 | Out-String
Write-Host "[OK] 已同步 tokscale.exe" -ForegroundColor Green
Write-Host "  来源: $Resolved"
Write-Host "  目标: $DestPath"
Write-Host "  版本: $($Ver.Trim())"
Write-Host "  提醒: release-portable/bin/tokscale.exe 为本地分发产物，切勿 git add 提交。" -ForegroundColor Yellow
