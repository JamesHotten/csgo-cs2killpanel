#requires -Version 7.2
param([Parameter(Mandatory)][ValidateSet('Start','Stop')][string]$Action)
$ErrorActionPreference = 'Stop'
$stateDir = Join-Path $env:LOCALAPPDATA 'Packages\KillConfirmGameBar.Overlay_5jgcw66eyez0m\LocalState'
if (!(Test-Path -LiteralPath $stateDir -PathType Container)) { throw '没有找到 KillConfirm 的本地数据目录。请先打开小组件。' }
$folder = Join-Path $stateDir 'Diagnostics'
$null = [IO.Directory]::CreateDirectory($folder)
$marker = Join-Path $folder 'record-gsi.txt'
if ($Action -eq 'Start') {
    $ticket = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    [IO.File]::WriteAllText($marker, "$ticket", [Text.Encoding]::ASCII)
    Write-Host '已请求开始 GSI 录制。请打开 Game Bar 小组件并进入对局。'
    Write-Host '收到数据后会生成 replay-*.jsonl。最长 30 分钟，每 32 MiB 自动分卷，每次服务进程内最多 8 卷（256 MiB）。'
    Write-Host 'R17 起按需附带 widget-*.jsonl 和 audio-*.jsonl 事件阶段记录，每文件最多 2 MiB，不录制画面或声音。'
} else {
    [IO.File]::WriteAllText($marker, '0', [Text.Encoding]::ASCII)
    Write-Host '已请求停止录制，保留所有已有文件。'
}
Write-Host "录制目录：$folder"
Start-Sleep -Milliseconds 850
$latest = Get-ChildItem -LiteralPath $folder -Filter 'replay-*.jsonl' -File |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if ($Action -eq 'Start' -and (!$latest -or $latest.Length -eq 0 -or $latest.LastWriteTimeUtc -lt [DateTimeOffset]::FromUnixTimeMilliseconds($ticket).UtcDateTime)) {
    Write-Host '尚未看到本轮数据。进图后请检查新文件是否持续增大。'
} elseif ($latest) {
    Write-Host "最新文件：$($latest.Name)  $($latest.Length) 字节"
} else {
    Write-Host '未找到任何录制文件。'
}
