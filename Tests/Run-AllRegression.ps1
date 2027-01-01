#requires -Version 7.2
[CmdletBinding()]
param(
    [string]$ReplayDir,
    [string]$FieldDir,
    [switch]$AllCaptures,
    [switch]$Extended,
    [string]$BridgeLog,
    [string]$Recording,
    [switch]$RealTime,
    [ValidateRange(0,3600)][int]$SoakSeconds=0,
    [string]$PreviousReport
)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
$out=Join-Path $root ('Output/Regression/'+(Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
$null=New-Item -ItemType Directory -Path $out
$rows=[Collections.Generic.List[object]]::new()
$styles=[Collections.Generic.List[object]]::new()
$metrics=[Collections.Generic.List[string]]::new()
$manifest=Join-Path $root 'KillConfirmService/Cargo.toml'
$simulationPattern='^test server::simulation::((?:\w+::)*\w+) \.\.\. (ok|FAILED|KC_METRIC)'
if($AllCaptures -and !$FieldDir){throw 'AllCaptures requires FieldDir'}
$ranDifferential=$false
$ranR14=$false
$ranR14Differential=$false
$ranR15=$false
$ranR16=$false
$ranR17=$false
$ranR18=$false
function Run-Check($title,$id,$program,$arguments){
    Write-Host "[$id] $title"
    $clock=[Diagnostics.Stopwatch]::StartNew()
    $lines=@(& $program @arguments 2>&1 | ForEach-Object { "$_" })
    $code=$LASTEXITCODE
    $lines | Set-Content -LiteralPath "$out/$id.log" -Encoding utf8
    $counts=0
    $pendingTest=$null
    foreach($line in $lines){
        if($id -in 'service','soak' -and $line -match $simulationPattern -and $Matches[2] -eq 'KC_METRIC'){ $pendingTest=$Matches[1] }
        if($pendingTest -and $line -match '^(ok|FAILED)$'){
            $line="test server::simulation::$pendingTest ... $line"
            $pendingTest=$null
        }
        if($line -match 'test result: ok\. (\d+) passed'){ $counts+=[int]$Matches[1] }
        if($line -match 'KC_METRIC (.+)$'){ $metrics.Add($Matches[1]) }
        if($line -match 'KC_STYLE (\w+) (\d+) (\d+) (\d+)'){
            $styles.Add([pscustomobject]@{风格=$Matches[1];资源包=[int]$Matches[2];事件组合=[int]$Matches[3];有音频路由=[int]$Matches[4]})
        }
        if($id -in 'service','soak' -and $line -match $simulationPattern -and $Matches[2] -ne 'KC_METRIC'){
            $rows.Add([pscustomobject]@{项目=$Matches[1];结果=if($Matches[2] -eq 'ok'){'通过'}else{'失败'};详情='服务端模拟';日志="$id.log"})
        }
    }
    $pass=$code -eq 0 -and ($program -ne 'cargo' -or $counts -gt 0)
    $rows.Add([pscustomobject]@{项目=$title;结果=if($pass){'通过'}else{'失败'};详情="$(if($program -eq 'cargo'){"$counts 项；"})$($clock.ElapsedMilliseconds) ms";日志="$id.log"})
}
function Offline($title,$id,$filter){
    Run-Check $title $id cargo (@('test','--offline','--manifest-path',$manifest,$filter,'--','--ignored','--nocapture','--test-threads=1'))
}
$vars='KC_REPLAY_DIR','KC_RECORDING','KC_REALTIME','KC_SOAK_SECONDS','KC_RECORD_GSI','KC_FIELD_DIR','KC_BRIDGE_FILE','KC_R13_CAPTURES'
$old=@{}
foreach($k in $vars){$old[$k]=[Environment]::GetEnvironmentVariable($k)}
Push-Location $root
try {
    $env:KC_RECORD_GSI='0'
    Run-Check '服务端全量测试（含模拟、经济与音频）' 'service' cargo @('test','--offline','--manifest-path',$manifest,'--','--nocapture','--test-threads=1')
    if($ReplayDir){
        $env:KC_REPLAY_DIR=(Resolve-Path -LiteralPath $ReplayDir).Path
        Offline '实战日志：工坊和搭档' 'practice' 'replay_practice_and_wingman'
        if(Test-Path -LiteralPath (Join-Path $env:KC_REPLAY_DIR '2026_12_31_165308.log')){
            Offline 'R20 接管穿透双杀、HE 四杀接刀杀和阵亡后三杀' 'r20local' 'r20_local_multikills'
        }
    }
    if($FieldDir){
        if(!$ReplayDir -or !$BridgeLog){throw 'A～E 回归需要同时指定 ReplayDir 和 BridgeLog'}
        $env:KC_FIELD_DIR=(Resolve-Path -LiteralPath $FieldDir).Path
        if($AllCaptures){
            Offline '全部实战录制：逐帧设置同步前后事件对照' 'r21archive' 'r21_archive'
        }
        $env:KC_BRIDGE_FILE=(Resolve-Path -LiteralPath $BridgeLog).Path
        if($AllCaptures -or (Test-Path "$env:KC_FIELD_DIR/replay-55280-1798821498335.jsonl")){
            Offline 'R24：CS2 团队奖励差额和跨回合助攻' 'r24field' 'r24_field_ct_and_assists'
        }
        if($AllCaptures -or (Test-Path "$env:KC_FIELD_DIR/replay-48948-1798825140283.jsonl")){
            Offline 'R24：七项实测完整事件顺序及金额' 'r24journal' 'r24_field_full_journal'
        }
        if($AllCaptures -or (Test-Path "$env:KC_FIELD_DIR/replay-4664-1798706105728.jsonl")){
            Offline 'R24：跨轮不补旧助攻，保留下次新助攻' 'r24assist' 'r24_field_assist_boundary'
        }
        if(Test-Path "$env:KC_FIELD_DIR/replay-5776-1798782157302.jsonl"){
            Offline 'R23：R22c 六组实录与反例' 'r23field' 'r23_field_'
        }
        if($FieldDir -and $ReplayDir -and (Test-Path "$env:KC_FIELD_DIR/replay-61224-1798740994517.jsonl") -and (Test-Path "$env:KC_REPLAY_DIR/2027_01_01_005344.log")){
            Offline 'R21 六组：重开、超时、回放、ServerLog、Legacy 和 Bridge' 'r21field' 'r21_field_'
        }
        if(Test-Path "$env:KC_FIELD_DIR/replay-26396-1798743808370.jsonl"){
            Offline 'R22 Legacy：重开、超时、封顶尾刀、安包换队接管' 'r22field' 'r22_field_'
        }
        Offline 'A～E 分段回归：六份 GSI、CS2 本地日志、Legacy Bridge' 'field' '::field::field_'
        if(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-26360-1798509773333.jsonl')){
            Offline 'CS2 纯 GSI 复测：投掷物、刀杀、安拆包' 'dec29' 'cs2_dec29_retest'
        }
        if(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-27832-1798514238954.jsonl')){
            Offline 'R6 纯 GSI：接管安包与击杀' 'r6pure' 'r6_pure_gsi'
        }
        if((Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-27832-1798515663783.jsonl')) -and
           (Test-Path -LiteralPath (Join-Path $env:KC_REPLAY_DIR '2026_12_29_114040.log'))){
            Offline 'R6 本地服：GSI 与服务器日志双向去重' 'r6local' 'r6_local_dual_feed'
        }
        if(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-15352-1798517760026.jsonl')){
            Offline 'R7 CS2 纯 GSI：满钱尾杀与阵亡后雷杀' 'r7cs2' 'r7_pure_cs2'
        }
        if((Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-15352-1798518518776.jsonl')) -and
           (Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-15352-1798519578589.jsonl'))){
            Offline 'R7 Legacy 纯 GSI：接管、安拆包与结算' 'r7legacy' 'r7_pure_legacy'
        }
        if(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-37204-1798532438167.jsonl')){
            Offline 'R8 Legacy 竞技与搭档：切枪、尾杀、接管、满钱拆包' 'r8legacy' 'r8_pure_legacy'
        }
        if((Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-15352-1798517125797.jsonl')) -and
           (Test-Path -LiteralPath (Join-Path $env:KC_REPLAY_DIR '2026_12_29_120550.log'))){
            Offline 'R7 CS2 本地服：GSI 和服务器日志顺序' 'r7local' 'r7_local_dual_feed'
        }
        if((Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-56604-1798535480254.jsonl')) -and
           (Test-Path -LiteralPath (Join-Path $env:KC_REPLAY_DIR '2026_12_29_171126.log'))){
            Offline 'R10 CS2 本地服：静默后穿墙、穿烟与接管双路去重' 'r10local' 'r10_wallshot_dual_feed'
        }
        if((Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-2736-1798537012481.jsonl')) -and
           (Test-Path -LiteralPath (Join-Path $env:KC_REPLAY_DIR '2026_12_29_173617.log'))){
            Offline 'R11 CS2 本地服：启动设置同步与首杀双路回归' 'r11local' 'r11_startup_settings_dual_feed'
        }
        # Fixed historical sample set only; never scan or replay unrelated sessions.
        $captureIds=@(
            '34776-1798467589855','34776-1798468483864','34776-1798469368984'
            '34776-1798470261329','34776-1798471155168','61828-1798471340625'
            '26360-1798509773333','27832-1798514238954','27832-1798515663783'
            '15352-1798517760026','15352-1798518518776','15352-1798519578589'
            '15352-1798517125797','37204-1798524374149','37204-1798524439257'
            '37204-1798532438167','56604-1798535480254','2736-1798537012481'
        )
        $missingCaptures=@($captureIds | Where-Object {
            !(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR "replay-$_.jsonl") -PathType Leaf)
        })
        if(!$missingCaptures.Count){
            $env:KC_R13_CAPTURES=$captureIds -join ';'
            Offline 'R13 全部 18 份录制：逐帧设置同步与完整事件序列对照' 'r13diff' 'r13_capture_differential'
            $ranDifferential=$true
        }
        if((Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-56188-1798549229752.jsonl')) -and
           (Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-55736-1798550498151.jsonl'))){
            Offline 'R14 Legacy 实录：同刻多杀、静默换边首杀和接管 FAMAS 穿墙对照' 'r14legacy' 'r14_field_'
            if(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-37980-1798550471426.jsonl')){
                Offline 'R14 三份新增录制：含服务重启片段的逐帧设置同步对照' 'r14diff' 'r14_capture_differential'
                $ranR14Differential=$true
            }
            $ranR14=$true
        }
        if(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-49368-1798600200376.jsonl') -PathType Leaf){
            Offline 'R15 实录：视角切换、空回合后的穿透与接管尾杀时序' 'r15legacy' 'r15_live_'
            Offline 'R15 新增 317 帧：逐帧设置同步对照' 'r15diff' 'r15_capture_differential'
            $ranR15=$true
        }
        if(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-49712-1798605646696.jsonl') -PathType Leaf){
            Offline 'R16 Legacy 纯 GSI：冻结期和正常接管、混合击杀、满钱拆包与阵亡后雷杀' 'r16legacy' 'r16_live_legacy_pure'
            Offline 'R16 C 组 686 帧：逐帧设置同步对照' 'r16diff' 'r16_live_capture_differential'
            $ranR16=$true
        }
        if(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-51900-1798607924866.jsonl') -PathType Leaf){
            Offline 'R17 Legacy 纯 GSI：接管多杀、快速双枪、尾杀结算和截顶' 'r17legacy' 'r17_live_legacy_pure'
            Offline 'R17 C 组 285 帧：逐帧设置同步对照' 'r17diff' 'r17_live_capture_differential'
            $ranR17=$true
        }
        if(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-49388-1798644376273.jsonl') -PathType Leaf){
            Offline 'R18 实战复测：官匹、A～E 与稳定性预试' 'r18matrix' 'r18_field_'
            $ranR18=$true
        }
        if(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR 'replay-44680-1798688527601.jsonl') -PathType Leaf){
            Offline 'R19 重开连杀和 23 轮官匹录制' 'r19match' 'r19_field_'
        }
        $r20=@(1798691083741,1798706105728,1798706659931,1798706871869)
        if(!($r20 | Where-Object {!(Test-Path -LiteralPath (Join-Path $env:KC_FIELD_DIR "replay-4664-$_.jsonl"))})){
            Offline 'R20 实录：超时与炸包、观战助攻、跳转与拆包' 'r20match' 'r20_field_'
        }
    }
    if($Recording){
        $env:KC_RECORDING=(Resolve-Path -LiteralPath $Recording).Path
        $env:KC_REALTIME=if($RealTime){'1'}else{'0'}
        Offline '脱敏 GSI 录制回放' 'recording' 'replay_recording'
    }
    Run-Check 'R23 三角洲拆包和胜利同帧分行绘制' 'DeltaObjective' pwsh @('-NoProfile','-File',"$PSScriptRoot/Regression/Test-DeltaObjective.ps1")
    Run-Check 'R17 录制诊断开关和隐私过滤' 'WidgetTrace' pwsh @('-NoProfile','-File',"$PSScriptRoot/Regression/Test-R17WidgetTrace.ps1")
    Run-Check '小组件卸载、延迟回调和重开' 'WidgetLifetime' pwsh @('-NoProfile','-File',"$PSScriptRoot/Regression/Probe-WidgetLifetime.ps1")
    if($Extended){
        foreach($case in 'CfFirstDraw','CrossfirePackLayers','DanmakuAnnotationGui','DanmakuAnnotationInfra','DanmakuEngine','DanmakuEventPools','DanmakuLaneLayout','DanmakuPacing','DanmakuSession','InstallerLog','NativePackGrid','PackCardOwnership','PackDropLifetime','PackImportQueue','PackLibraryBasics','ToolCompatibility','ValorantEditors','ValorantIconEditor','ValorantVoiceRepair'){
            Run-Check $case "extra-$case" pwsh @('-NoProfile','-File',"$PSScriptRoot/Regression/Test-$case.ps1")
        }
        Run-Check '自定义动画序列导入导出' 'extra-CustomSequences' pwsh @('-NoProfile','-File',"$PSScriptRoot/CustomSequences/Test-CustomSequences.ps1",'-OutputDirectory',"$out/CustomSequences")
    }
    if($SoakSeconds){
        if($SoakSeconds % 10){throw 'SoakSeconds 需为 10 的倍数'}
        $env:KC_SOAK_SECONDS="$SoakSeconds"
        Offline '每秒 10 杀定时压力' 'soak' 'paced_soak'
    }
    foreach($case in 'WidgetDispatch','PackSwitchIsolation','WallshotVisibility','Cod2022SplashQueue','CrossfireEventIcons','CombatConfirmation','CsolLastKill','FeedbackIsolation','Battlefield5Order','LegacyBridgeStatus','FeedbackFrames','ValorantBuiltInLegacyIcons','GsiConfigConsistency','CrossfirePreloading','CrossfireStyle2','Battlefield2042Feedback','OverwatchPreview','NoAuthorOrOnlineUpdate'){
        Run-Check $case $case pwsh @('-NoProfile','-File',"$PSScriptRoot/Regression/Test-$case.ps1")
    }
} finally {
    Pop-Location
    foreach($k in $vars){[Environment]::SetEnvironmentVariable($k,$old[$k])}
}
$failed=@($rows | Where-Object 结果 -eq '失败').Count
$status=if($failed){"发现 $failed 项失败（含子项）"}else{'本次已运行项目通过'}
$delta='未指定上一份报告。'
if($PreviousReport){
    $prev=Get-Content -Raw -LiteralPath $PreviousReport | ConvertFrom-Json
    $diff=foreach($row in $rows){
        $last=$prev.checks | Where-Object 项目 -eq $row.项目 | Select-Object -First 1
        if(!$last){"新增 $($row.项目)"}elseif($last.结果 -ne $row.结果){"$($row.项目)：$($last.结果) → $($row.结果)"}
    }
    $delta=if($diff){$diff -join '；'}else{'共同测试项状态无变化。'}
}
$notRun=@('真实游戏画面、出声、Game Bar 内存和长时间稳定性','真实联机及服务器连接')
if(!$Recording -and !$FieldDir){$notRun+='真实 GSI 录制（已运行合成回放）'}
if(!$ReplayDir){$notRun+='本地实战日志'}
if(!$SoakSeconds){$notRun+='定时压力'}
if(!$ranDifferential){$notRun+='R13 逐帧设置同步对照（需要完整的 18 份本地录制）'}
if(!$ranR14){$notRun+='R14 Legacy 穿墙实录（需要主场、接管两份录制及对应的独立服日志）'}
if(!$ranR14Differential){$notRun+='R14 逐帧设置同步对照（需要主场、服务重启和接管三份录制）'}
if(!$ranR15){$notRun+='R15 静默穿透、接管尾杀和设置同步（需要 12 月 30 日录制及对应的独立服日志）'}
if(!$ranR16){$notRun+='R16 Legacy 纯 GSI 接管与设置同步（需要 12 月 30 日 C 组录制）'}
if(!$ranR17){$notRun+='R17 Legacy 纯 GSI 接管与设置同步（需要 12 月 30 日 13:18 录制）'}
if(!$ranR18){$notRun+='R18 实战回归（需要 12 月 30 日晚 20 段录制和对应服务器日志）'}
[ordered]@{created=(Get-Date -Format o);checks=$rows;styles=$styles;metrics=$metrics;notRun=$notRun;comparison=$delta} | ConvertTo-Json -Depth 6 | Set-Content "$out/report.json"
$heading=[Net.WebUtility]::HtmlEncode($status)
$delta=[Net.WebUtility]::HtmlEncode($delta)
$detail=[Net.WebUtility]::HtmlEncode(($metrics -join ' · '))
$summary=$rows | ConvertTo-Html -Fragment
$matrix=$styles | Sort-Object 风格 | ConvertTo-Html -Fragment
@"
<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>KillConfirm 离线回归</title>
<style>body{font:16px/1.65 "Microsoft YaHei",sans-serif;max-width:1080px;margin:40px auto;padding:0 16px;color:#153045}table{border-collapse:collapse;width:100%}th,td{padding:7px 12px;text-align:left;border-bottom:1px solid #ccdce8}th{background:#13394d;color:white}tr:nth-child(even){background:#eff6f9}p{overflow-wrap:anywhere}h2{margin-top:32px}</style>
<h1>KillConfirm · 离线回归</h1><p>$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') ｜ $heading</p>
<p>未测：$($notRun -join '；')。</p><p>对比：$delta</p>
<h2>离线指标</h2><p>$detail</p>
<p>burst_ms 为重复帧突发耗时。pair_p95_us 为定时测试中一对原始帧与重复帧的处理时长第 95 百分位（微秒），不含真实渲染、音频设备延迟。recorded_frames 包含合成回放。</p>
<h2>检查明细</h2><p>服务端总数包含模拟子项，不重复累加。日志位于本报告同目录。</p>
$summary
<h2>内置音频清单</h2><p>每包解析 20 种组合并解码命中的文件。未命中不等于故障：专属事件、回退及静音设计各不相同，PUBG 内置包为静音。随机语音可能使文件数略有变化。不代表所有动画已上屏。</p>
$matrix
</html>
"@ | Set-Content "$out/report.html"
Write-Host "$status · $out/report.html"
if($failed){exit 1}
