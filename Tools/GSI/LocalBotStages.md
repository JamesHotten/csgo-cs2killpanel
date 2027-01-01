# CS2 本地实战专项

仅用于 Invoke-LocalBotPilot.ps1 创建的本机 Dust II 练习局，不能用于匹配、平台或远程服务器。测试期间不要操作键鼠，前台改变就停止。先确认录制有效、Game Bar 和小组件心跳正常；Game Bar 退出时不要仅凭服务存在继续验收画面。

用 PowerShell 7 调用 `./Tools/GSI/Watch-LocalBotPilot.ps1 -Run $run -Stage kclab,kcstart`。后续每步单独传入下表的别名，观察游戏确认上一步完成再继续。默认控制台关闭；已打开用 -ConsoleOpen，要保持打开用 -LeaveOpen。不要在按住动作时切走；用 kcrelease 结束持续动作。没有自动抢焦点或改键。每轮重新检查阵营、存活、目标和 C4 所有权。

| 场景 | 分步操作 | 核对 |
|---|---|---|
| 安包 | T 持包，kcpos 确认坐标，kcplant，等成功后 kcrelease | 个人安包一次；掉包不算 |
| 拆包 | kcflip 换 CT，确认存活或接管后回到 C4，选择是否 kckit，kcuse 约 10 或 5 秒，kcrelease | 本人开始、有无钳、成功和个人事件。kcsite 只适配本次特定出生点 |
| 投掷物 | kcp 放置目标，kche 或 kcfire，确认已装备，kcfireon，kcfireoff，投出后 kck | 服务器 hegrenade 或 inferno，与手持刀分开；死亡后仍核对击杀时间 |
| 穿墙 | kcwallspot 后确认落点，kcp 放目标，kcmid 回到门另一侧，kcawp、kcwallangle，校准后 kcfireon、kcfireoff | 以服务器 penetrated、headshot 分别为准；不以门的位置推断穿墙 |
| 接管 | kct 增加队友，kcr 重开，kcd 自杀，观察队友后 kcuse、kcrelease | 先用游戏接管提示和 HUD 确认；观战不算。重复武器或 C4 测试 |

结束后对同一 Run 执行 Stop 和 Cleanup，核对哈希。分析命令为 `node Tools/GSI/Measure-LocalBotStages.mjs <Run> <PID-毫秒时间戳> ...`，列出本轮每个 replay 文件去除 replay- 和 .jsonl 后的键。报告在 Output/LiveR17 对应目录的 stages.md。服务重启要传入重启前后所有片段；重启空档、缺失的组件记录均不算通过。仅限单个真人和机器人。服务器日志只有秒级精度，多杀无法唯一对齐时人工复核。报告不证明实际听到声音或看到画面。
