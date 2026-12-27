# Kill Confirm Overlay 5.2.0.3

已有版本请用 NoDependencies 原位升级，不要先卸载。首次安装建议 WithDependencies。使用测试证书，请核对 SHA-256。

- 击杀标签优先显示匹配到的被击杀者名字。无法确定时保留敌方阵营名称，不等待日志、不补播。
- 支持 CS2 本地日志、Legacy Bridge 和 GSI 连续玩家状态。切换视角、同时多人死亡或资料不足时避免误报。普通联机不保证提供名字。
- Legacy Bridge 0.3.0 增加普通击杀名称记录。已安装 SourceMod 的本地客户端或独立服务器可将附件 killconfirm_bridge.smx 放入 csgo/addons/sourcemod/plugins，重启或重载插件。旧桥接器仍兼容。纯客户端无需安装 SourceMod。

验证范围为自动化测试及编译，未逐一进行游戏内实战。
