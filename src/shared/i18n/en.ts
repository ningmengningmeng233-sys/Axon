import type { LocalePattern } from './index.ts';

const F: ReadonlyArray<(...a: string[]) => string> = [
  (_, v, p) => `Downloading update${v ? ` ${v.trim()}` : ''}${p ? ` (${p})` : '...'}`,
  (_, v) => `Update${v ? ` ${v.trim()}` : ''} ready, restarting...`,
  (_, m) => ['Jan','Feb','Mar','Apr','May','Jun','Jul','Aug','Sep','Oct','Nov','Dec'][Number(m) - 1] || `M${m}`,
  (_, a, b) => b ? `${a} apps · ${b} models` : `${a} apps`,
  (_, m, n) => n ? `Undo ${m}m (${n})` : `Undo ${m}m`,
  (_, p, c, h, a) => a ? `${p} · ${c} calls · ${h} cache · ${a} Axon` : `${p} · ${c} calls · ${h} cache`,
  (_, t, c) => c ? `Axon saved ${t} tokens (${c} deduplicated reads)` : `Axon saved ${t} tokens`,
  (_, c, b, p, s) => `${c} calls · Max burst ${b}${p ? ` · ${p}s poll` : ''} · Path ${s}`,
  (_, r, rest) => rest ? `Round ${r} · ${rest}` : `Round ${r}`,
];
const B = `~0连接
~2自动
~4失败
~5复制
~7本机
~8文件
~9模型
~a额度
~b· 
~c打开
~d ~b
~e电脑
~f开启
~g用量
~h，请
~i地址
~j手机
~k密钥
~l配置
~m正在
~n网页
~o智枢
~p当前
~q确认
~r本地
~s一键
~t验真
~u桌面
~v暂无
~w接入
~x记录
~y检查
~z扫描
~A点击
~B测速
~C线路
~D工具
~E切换
~F模式
~G~8夹
~H安全
~I恢复
~J保存
~K软件
~L可用
~M：:
~N下载
~O扩展
~P^已
~Q检测
~R状态
~S引擎
~T登录
~U设置
~V账号
~W粘贴
~X）$
~Y悬浮
~Z移除
~+运行
~-代理
~<生成
~>启动
~[查看
~]网址
~_中转
~{完成
~|刷新
~}完整
~:支持
~,客户
~.统计
^0操作
^1版本
^4云~e
^6导出
^7撤回
^8流式
^9关闭
^a套餐
^b密码
^c加密
^d端口
^e皮肤
^f命令
^g重新
^h通过
^i对比
^j同步
^k浏览
^l读取
^m专属
^n允许
^o预览
^p)」
^q自定
^r访问
^t网络
^u调用
^v改动
^w「(
^x，已
^y已~5
^z请先
^A校验
^B系统
^C~,端
^E缓存
^F目录
^G更新
^H异常
^J项目
^K执行
^L写入
^M费用
^N~Y球
^O使用
^P修改
^Q管理
^R远程
^S固定
^U中…
^V服务
^X即可
^Y→ 
^Z远端
^+快捷
^-历史
^/明细
^<断开
^>就绪
^[^k器
^]覆盖
^_*个
^{~M]
^|·\\
^}^|s
^:^}*
^,[^{
^.^,\\
@0^.s
@1@0*
@2默认
@3接口
@4开始
@5重试
@6直接
@7*^:
@8s@7
@9\\@8
@a^q义
@b@1(
@c控制
@e峰值
@f数据
@g重连
@h@b.
@i@h+
@j还原
@k隐藏
@l注册
@m停用
@n本次
@o能力
@p探测
@q只读
@r（(
@s~_站
@t面板
@u提示
@v直连
@w授权
@x窗口
@y协议
@z向导
@A配对
@B评估
@C分钟
@D拉取
@E趋势
@F，不
@G备份
@H~n~a
@I消耗
@J最新
@K加载
@L全部
@M识别
@N提醒
@O周期
@P任务
@Q暂不
@R网关
@S安装
@T中继
@U活跃
@V应用
@W输入
@X微信
@Y~Q到
@Z今日
@+长按
@-选择
@/凭据
@<扫码
@>失效
@[设为
@]域名
@_返回
@{重置
@|尚未
@}确定
@:保留
@,安卓
@.公网
!0 ›
!1已~f
!2d~d
!3发给
!4节点
!5诊断
!6云端
!7立即
!8响应
!9升级
!a请求
!b渠道
!c研判
!d在线
!e里的
!f凭证
!g无法
!h（如
!i请在
!j（已
!k@i)
!l^w.
!m!l+
!n!m^p
!o~u端
!p菜单
!q处理
!r内置
!s展开
!t全机
!u~0~i
!v图片
!w输出
!x对话
!y红线
!z连上
!A通道
!B实测
!C放行
!D会话
!E超时
!F点「
!G回复
!H上方
!I建议
!J随时
!K悬停
!L显示
!M!k$
!N*项
!O审批
!P清除
!Q脱敏
!R日志
!S路径
!T有效
!U~0^b
!V整段
!W稳连
!X收藏
!Y删除
!Z环境
!+批量
!-启用
!/保护
!<），
!>动态
![没有
!]下方
!_暂时
!{会~2
!|*天
!}s^_
!:\\!}
!,)!:
!.+!,
%0d!.
%1\\%0
%2e!2
%3 ^Y
%4~g~.
%5^a~a
%6(%1
%7暂停
%8账单
%9右键
%a停止
%b规则
%c二维
%d添加
%e列表
%f探针
%g更多
%h速率
%i模块
%j曲线
%k链接
%l抖动
%m导入
%n出门
%o验证
%p其他
%q不足
%r停顿
%s核验
%t临时
%us~d
%v采集
%w降智
%x并发
%y官方
%z分布
%A。$
%B的 
%C已^9
%D~n桥
%E~h稍
%F用户
%G深度
%H原生
%I玻璃
%J变更
%K正常
%L工作
%M视图
%N常用
%O走势
%P首页
%Q需要
%R高危
%S拒绝
%T成功
%U每日
%V手动
%W余额
%X速度
%Y采样
%Z弹窗
%+自己
%<静态
%>剪贴
%[热力
%]发现
%_:：
%{)（
%|*次
%}的~G
%:@c台
%,新^1
%. ▾
&0 步
&1近\\
&2@9(
&3中文
&4主@t
&5报告
&6快速
&7注入
&8备用
&9背景
&a%c码
&b详情
&c光学
&d基线
&e比对
&f摘要
&g后@5
&h最大
&i配额
&j签发
&k转发
&l日均
&m累计
&n托管
&o基准
&p实时
&q后台
&r普通
&s指标
&t^8~B
&u复检
&v已存
&w通用
&x会被
&y下面
&z按钮
&B（仅
&C清理
&D常规
&E复用
&F无需
&G可扫
&H」，
&I首次
&J延迟
&K右侧
&L变色
&M统一
&N启停
&O^o~F
&P指令
&Q真实
&R间隔
&S一致
&T评测
&U时间
&V吗？
&We~d
&X^4~0
&Y~7 
&Z:…
&+免@l
&-~t台
&/全~2
&<已@[
&>%>板
&[%E候
&]侧边
&_停靠
&{新版
&|排查
&}重测
&:睡眠
&,技术
&.入口
=0监控
=1分词
=3上次
=4隔离
=5进入
=6无线
=7查询
=8提供
=9流畅
=a名称
=b对方
=c开发
=d影响
=e耗尽
=f签名
=g后，
=h勾选
=i交卷
=j拦截
=k，或
=l电源
=m的「
=n重复
=o点此
=p组件
=q一个
=r 天
=s替换
=t试色
=u连通
=v目标
=w暂未
=x说明
=y匹配
=z需在
=A调试
=B剩余
=C方式
=D（不
=E一下
=F分组
=G，未
=H字符
=I始终
=J重启
=K高级
=L体检
=M旧版
=Nn~d
=Os!N
=P\\=O
=Q)=P
=R+=Q
=Sd=R
=T\\=S
=U(=T
=V)~X
=W@i?
=X!5包
=Y&9图
=Z~0~C
=+~0@z
=-~r~k
=/%L区
=<已^<
=>~+中
=[已^>
=]@4~0
=_^S@]
={~L~9
=|仅@q
=}已~J
=:&YA
=,&T题
=.@A码
;0@}要
;1s!|
;2\\;1
;3=:I
;4;3 
;5);2
;6+;5
;7d;6
;8\\;7
;9*%6
;as;9
;b\\;a
;c=W)
;d兼容
;e计价
;f已切
;g外观
;h搜索
;i规矩
;j区间
;k图标
;l同时
;m程序
;n冻结
;o排行
;p稳定
;q汇率
;r估算
;s黑曜
;t自建
;u快照
;v按需
;w终端
;x极速
;y命中
;z思考
;A外部
;B移动
;C留意
;D耗时
;E置顶
;F来源
;G最近
;H%D~O
;I单独
;J继续
;K贴入
;L独立
;M上下
;N不上
;O（免
;P，点
;Q，用
;R展示
;St~d
;T等待
;U摸底
;V折叠
;W」或
;X发送
;Y下次
;Z留空
;+整份
;-了，
;/后再
;<标识
;>绿灯
;[风格
;_为「
;{步骤
;|填入
;}专项
;:（可
;,存在
;.外泄
?0权限
?1格式
?2边界
?3不可
?4底层
?5一条
?6策略
?7测试
?8首字
?9功能
?a前的
?b可在
?c精确
?d(;8
?e~h先
?f已~I
?g已~|
?h未~>
?i改~8
?j&0：
?k!w块
?l已~T
?m!y仍
?n防%w
?o或~-
?p~A「
?q%[图
?r此~G
?s（~A
?t~I到
?u处^v
?v+=V
?w~o~d
?x~s~5
?yy~d
?z&/~F
?A!V^7
?B~j@<
?C~9~t
?D 或
?E@s~]
?F近 
?G^Z!D
?H~z;4
?I~2@g
?J*?d
?Ks?J
?L&1?K
?M[%_
?N?M]
?O%u$
?P.?v
?Qs%|
?R\\?Q
?S)?R
?T+?S
?U@r?P
?V)@9
?W1~d
?X$?W
?Y仪表
?Z界面
?+（@2
?-花费
?/t%2
?<给 
?]~w~i
?_@u词
?{作废
?|昨日
?}收起
?, 秒
?.~2@M
#0专用
#1仅!o
#2单日
#3修复
#4体积
#5透明
#6已收
#7过期
#8冷却
#9 周
#a● 
#b已@>
#c接收
#d不~}
#e清空
#f特征
#g场景
#h参考
#i大小
#j屏幕
#k完工
#l均线
#m^c!X
#n风险
#o取消
#p出口
#q口令
#r连续
#s主力
#t部分
#u疑似
#v已@k
#w装好
#x生效
#y回显
#z=9度
#A偏高
#B换肤
#C结束
#D第 
#E版或
#F 的
#G任意
#H存入
#I保险
#J这里
#K结果
#L脚本
#M（%R
#N插电
#O=-」
#P，绝
#Q任何
#R原有
#S后将
#T后可
#U极简
#V对应
#W~h~y
#X余量
#Y这个
#Z你%+
#+@R与
#-~+时
#/触发
#<敏感
#>，@6
#[放大
#]分段
#_近期
#{批准
#|，!J
#}鼠标
#: 个
#,@Q~:
#.，按
*0设备
*2断线
*3!+~t
*4（请
*5到原
*6未^h
*7通透
*8计数
*9，~m
*a@n~w
*b禁用
*c测通
*d开销
*e切词
*f什么
*g提交
*i排序
*j未找
*k增量
*l漂移
*n样子
*o~U中
*p^d号
*q字节
*r调整
*u绑定
*w，(
*x)）
*y用时
*z ^m
*B?&Z
*C(*B
*E*C|
*F*E\\
*G*F.
*H*G{
*J*H3
*K*J}
*L*K)
*M??V
*N+*M
*O.*N
*P(*O
*Q&2.
*U*Q+
*Vo=N
*W&]&_
*X ▴
*Y@J~i
*Z^g~y
*+^N^e
*-^c~J
*/^-~x
*<!h 
*>&E~7
*]^z~W
*_@3~k
*{)~d
*|~L~l
*}~c%4
*:~d~A
*,!i!o`.split('\n');
let raw = `~o	Axon
&3%F%BAI ~a总管 + ~r~H~0器	AI Quota Hub & Local Security Bridge
?w&3%F%BAI ~a总管 + ~r~H~0器	Ax*VAI Quota Hub & Local Security Bridge
~o（Axon）— &3%F%BAI ~a总管 + ~r~H~0器	Axon — AI Quota Hub & Local Security Bridge
?w^O?Y板	Ax*VUsage Dashboard
?w%4	Ax*VUsage Analytics
?w~H!O	Ax*VSecurity Approval
?w^N	Ax*VFloating Orb
?w^+!p	Ax*VQuick Menu
?w*W	Ax*VEdge Dock
?Z语言	Interface Language
简体&3?+）	Chinese (Simplified)
看~a和?-	Quota & Spend
让 AI ~H^0~G	Safe AI Folder Access
让 AI ~H^0我%}	Let AI Safely Work on My Folders
两个都要	Both (Full Suite)
~p^1过旧^x%7~f新的&X?e在&4顶部~N&{	Version outda?/cloud bridge paused; download the update in the main panel
~p^1过旧^x%7~f新的&X?e在顶部~N&{	Version outda?/cloud bridge paused; download the update at the top
~v AI ^P可@j~x	No restorable AI file edits yet
^6 HTML %8&5	Export HTML Billing Report
未选?<AI %}	No AI workspace folder selected
~c?<AI %}	Open AI workspace folder
%G (15~35s)	Deep (15-35s)
Ollama (~r)	Ollama (Local)
装 Tailscale	Install Tailscale
?x!3 Muse	Copy Prompt for Muse
&6 (5~15s)	Quick (5-15s)
~o^N^+!p	Axon Orb Quick Menu
OpenAI ;d	OpenAI Compatible
Claude @3	Anthropic Claude
Gemini @3	Google Gemini
!P@a^e~4	Failed to clear custom skin
~0 Gemini	Connect Gemini
^y~7?]	Copied local base URL
Top 10 ~9	Top 10 Models
@k?_&7&|	Hidden System-Prompt Injection Check
USD %H;e	Native USD Pricing
@Z AI @I	Today AI Usage
?f&X	Resumed cloud bridge connection
;f回「先~q」	Switched back to "Ask First"
同Wi-Fi@v	LAN QR Gate
@+?{并重~<	Hold to revoke & regenerate
^z@-落地!4	Select an exit node first
@Z vs ?|	Today vs Yesterday
本月 vs 上月	This Month vs Last Month
~o Axon	Axon
^6!Q=X	Export Diagnostic Bundle
;g与磨砂%I	Appearance & Frosted Glass
^Q^+项!0	Customize!0
50%（五折）	50% (Half Price)
20%（两折）	20% (80% Off)
10%（一折）	10% (90% Off)
&+&8~C	Zero-Signup Backup Tunnel
~v可@j~x	No restorable snapshots yet
HTML %8	HTML Report
@a%9!p	Customize Quick Menu
从%9!p~Z	Remove from quick menu
@4/%a~0	Connect / Disconnect
~s静音或~f	Mute or enable completion chime
~D / ~9	App / Model
?}&-*X	Hide Workbench*X
已接住拖放~8	Dropped File Ready
~c&4~U	Open Main Settings
~m~B~C…	Probing route latency...
~J=Y~4	Failed to save wallpaper
!q=Y~4	Failed to process wallpaper
!P=Y~4	Failed to clear wallpaper
?f!r^e	Restored built-in orb skin
已~Z@w^F	Removed extra authorized folder
?f!6~0	Resumed cloud connection
~5到~u~4	Failed to copy app to Desktop
?g%5	Plan quotas refreshed
已&}%5	Retested plan quotas
~c%:~4	Failed to open console URL
!Q JSON	Redacted JSON
%J^-与^7	Change History & Rollback
;g与^r%b	Themes & Folder Rules
^A~d~B	Verif?ySpeed
^B PATH	System PATH
~5关&:^f	Copy No-Sleep Cmd
~0&+~C	Start Quick Tunnel
~c~O~G	Open Extension Folder
已^g~Q~j	Rechecked connected phones
?g@J~R	Status refreshed
~m~>~S…	Starting engine...
~N并~f~S	Download & Start Engine
~v^h项~x	No passed checks recorded
站点 / ~9	Endpoint / Model
~<&a~4	QR failed
~E^N~4	Orb toggle failed
^6=X~4	Diag export failed
@K@j点~4	Checkpoint load failed
~o帮你省下	Saved by Axon
~c!R^F	Open Log Folder
~y^G~4	Update Check Failed
~0@3~i	MCP Endpoint URL
~5*Y	Copy Latest URL
USD ;e	Priced in USD
~|%5	Refresh Quotas
@H^Q	Web Quota Gateway
!s@L!0	View All!0
10?,就通	Ready in 10s
[&,&b]	[Technical Details]
;h~U项…	Search settings...
@x与^N	Window & Orb
!7!t~z	Scan All Now
=Z~U	Bridge Tunnel Route
^l;i~4	Failed to load folder rules
~5!u	Copy Bridge URL
K 线波动图	K-Line Volatility
@k&7&|	Hidden Prompt Check
~B 1 轮	1 Round
~B 3 轮	3 Rounds
?.@y	Auto-Detect Protocol
已接 MCP	MCP Connected
未接 MCP	Without MCP
水波&c焦散	Optical Water Caustics
智谱 GLM	Zhipu GLM
未归类~G	Uncategorized Folder
未归属~G	Unassigned Folder
~c=+	Open Wizard
^l!v~4	Failed to read image
~J;g~4	Failed to save appearance
~|^F~4	Failed to refresh folders
~Z^F~4	Failed to remove folder
~f@A~4	Failed to start pairing
^t~0%K	Network connectivity OK
~|~a~4	Failed to refresh quotas
~J@/~4	Failed to save cred
!P@/~4	Failed to clear cred
+ %d^a	+ Add Custom Plan
JSON!S	JSON Path
^R隧道^H	Tunnel Error
~s@L~f	Enable All
!7~I~0	Resume Connection
*Z~R	Recheck Status
%a~p~0	Stop Current Tunnel
@m^m&.	Revoke Gemini Entry
~c~O^F	Open Extension Folder
@m~H&.	Stop LAN Gate
~c^Q@t	Open Console
~5?]	Copy Base URL
~5=-	Copy Local Key
~5^R~i	Copy Remote URL
~5#0~k	Copy Remote Key
#1~L	Desktop app only
~v@e~x	No peak record
~v~9~x	No model data yet
~v!T观测	No active days
;j单月@e	Peak Month
;j单周@e	Peak Week
;j#2@e	Peak Day
~v^J~x	No project records
?}^/*X	Collapse*X
~[^/%.	Details%.
近5h无^/	No activity in 5h
%H~}~:	Full native capability verified
^-&d&e	Baseline Comparison
^8!8中断	Stream interrupted before completion
~5^i&f	Copy Leaderboard
@K!R~4	Log load failed
^K#3~4	Repair failed
!q!v~4	Image error
~E^e~4	Theme switch failed
~E币种~4	Currency switch failed
~o灵动岛	Axon Dynamic Island
!1自启	Launch at login enabled
%C自启	Launch at login disabled
~m!9…	Upgrading...
已~2回滚	Auto-Rolled Back
请稍&g	Please try again later
忽略此^1	Ignore this version
仅!u	Endpoint URL Only
仅!U	Access Token Only
未选~G	No Folder Selected
未选=/	No Workspace Selected
@2~G	Default Folder
~p~G	Current Folder
^L前~q	Ask Before Write
+ 加^F	+ Add Folder
~c~G	Open Folder
?z	Full-Auto Mode
整合~D箱	Integrated Toolbox
主%M~E	Switch Primary View
~G信息	Workspace Info
~[~G	List Folder
&+~C	Quick Tunnel
仅~7^O	Localhost Only
;g与%I	Appearance & Glass
=0与~a	Monitor & Quotas
~0与^6	Bridge & Export
⇩ 贴~u	⇩ Pin to Desktop
^J;k款	App Icon Edition
^N#4	Orb Size
%I#5度	Glass Opacity
%I模糊度	Glass Blur
选~e~K	Pick App
加%N~]	Add Website
@N已静音	Alerts Muted
~c&4	Open Main Panel
~K与~9	Apps & Models
&h化@x	Maximize Window
=1器校准	Tokenizer Calibration
3&0用法	3 Quick Steps
2 种用法	2 Evaluation Modes
仅@n^n	Allow Once
#6到~8	Dropped File Ready
^4已连	Cloud Online
彗星极光环	Comet Aurora Ring
琉璃液珠球	Liquid Glass Droplet
特斯拉离子	Tesla Plasma
5h &i	5h Quota
@+以~q	Hold to Confirm
@+以^<	Hold to Disconnect
@+以^7	Hold to Rollback
未知~G	Unknown Folder
~u^N	Desktop Floating Orb
*+	Orb Skin
@a!v	Custom Image
;l@w：	Also granted:
;l@w中	Also Granted
=<~0	Connection stopped
^j已#7	Sync Expired
已?A	Rolled Back
未@M~a	Quota fields not detected
;g与%b	Themes & Rules
^6=X	Export Diagnostics
^6排障包	Export Crash Bundle
换^S!W	Switch to Persistent URL
~0^4	Connect Cloud AI
选~C~0	Choose Route
~m~c…	Opening...
~m~E…	Switching...
去官网~N	Official Download
~m~0…	Connecting...
~m&j…	Issuing...
~H&k中	Forwarding Securely
已*-	Encrypted in Vault
^y~]	Copied URL
~j可@<	Phone QR Ready
~7=>	Running Locally
~>并~c	Start & Open
选;m~8	Pick Executable
从%e~Z	Remove from List
~N~S中	Downloading Engine
#8退避中	Cooling Down
~S=[	Engine Ready
已解除;n	Slot unfrozen
纯净^[	Clean Browser
住宅 IP	Residential IP
7 月均值	7M MA
7#9均值	7W MA
7 &l值	7D MA
7 &l线	7D Moving Avg
&m总@I	Cumulative Tokens
&m总^M	Cumulative Cost
^J总~g	Project Tokens
AI 回答	Output
按~g ↓	Tokens ↓
按^M ↓	Cost ↓
最早移出窗	Next Window Release
12h~g	12h Tokens
12h!a	12h Calls
@o@B：	Capability Eval:
不参与;o	excluded from ranking
@a!b	Custom Endpoint
扣减可信度	Confidence penalty
无多余&7	Clean prompt overhead
%f;p性	Probe Stability
@k此~l	Hide this endpoint
#a限流中	#aRate Limited
^C&n	Client-Managed
~k#b	Invalid Key
~r?h	Offline Locally
测同款~_	Test Relay
非^8!8	Non-Streaming Reply
~B未~{	Speed Test Incomplete
已#c!w	Received Output
@f#d	Incomplete Stream
#e^i榜	Clear Leaderboard
=1器#f	Tokenizer Signature
&<&o	Saved as baseline
~o~0	Axon Bridge
~o省下	Saved by Axon
~o待机	Axon Standby
简体&3	Chinese (Simplified)
^O#g	Usage Mode
~y^G	Check Updates
@L^-	All Time
;e币种	Display Currency
30?,	30 sec
2 @C	2 min
5 @C	5 min
~|!R	Refresh Logs
~s!9	Upgrade Now
!9~4	Upgrade Failed
~E^e	Switch theme
~c~U	Open Settings
@k@t	Hide Panel
~N&{	Download Update
=]	Connect
%a~0	Disconnect
!U	Access Token
~s^<	Instant Cut
选~G	Choose Folder
^n^L	Writable
%g%.	More%.
!7~|	Refresh Now
~.@O	Time Period
&p;q	Live FX
^E;q	Cached FX
#h;q	Ref FX
;r^M	Est. Spend
~p%h	Live Rate
~|~a	Refresh
~l!0	Configure!0
@H	Web Quota
^/!0	Details!0
^i!0	Compare!0
~v%O	No Trend Data
%4	Analytics
写二进制	Write Binary
&q@P	Background Job
=_	Fixed Domain
&,&b	Technical Details
^9@u	Dismiss notification
~U@t	Settings Panel
^9~U	Close Settings
%P%i	Home Modules
退出~o	Quit Axon
&r@x	Normal Window
~I!r	Reset Skin
;s光棱	Obsidian Prism
球体#i	Orb Size
烟熏%I	Smoked Glass
;s&c	Obsidian Optical
暖炭玄岩	Warm Carbon
白昼冷晶	Daylight Crystal
?Z缩放	UI Scale
~r选图	Local Image
~I@2	Restore Defaults
!t~z	Full Scan
~Q^U	Checking...
!r@v	Built-in Direct
强制@v	Direct Connection Only
~J;t	Save Custom Relay
^t自诊	Network Check
#j左侧	Left Edge
~p!p	Active Shortcuts
=+	Connection Wizard
?B	Phone QR Access
?C	Model Verify
换球^e	Orb Skins
#k@N	Task Alerts
~|~g	Refresh Usage
^e%.	Theme%.
^6%.	Export%.
!7~z	Scan Now
~g总览	Usage Overview
核心&s	Key Metrics
%j#l	Area & Moving Avg
按!x数	By Sessions
^E^l	Cache Read
重扫~7	Rescan Local
&t	Speed Test
@D~9	Fetch Models
#m	Save Relay
@4~B	Run Speed Test
@4~t	Verify Model
~s~t	Verify Now
!7!c	Evaluate Now
%Q~q	Confirm Required
%R!y	Critical Redline
%S此项	Deny Request
^0类型	Action Type
#n@B	Risk Assessment
涉及~8	Affected Files
等你~q	Awaiting Approval
@Z@I	Today Spend
^+动作	Quick Actions
← @_	← Back
~5%k	Copy Link
~5~4	Copy Failed
彗星极光	Comet Aurora
微缩星河	Mini Galaxy
琉璃液珠	Liquid Glass
水波焦散	Water Caustics
钛金虹彩	Titanium Prism
近7&l	7D Avg
@Z&o	Daily Ref
离线^E	Cached
即将@{	Resets soon
@|~|	Not refreshed
通义千问	Qwen
硅基流动	SiliconFlow
~H~q	Security Confirmation
~q^0	Confirm Action
@+^7	Hold to Undo
松开#o	Release to cancel
轻微%l	Mild Jitter
明显卡顿	Stuttering
&}~a	Retry Quota
稍&g	Retry Later
~l@/	Set Credentials
~r~z	Local Scan
~r~9	Local Model
%m^-	Imported
@Q@N	Mute Alert
绿 C1	Green C1
~0出错	Tunnel Error
~0~4	Connection Failed
~q~E	Confirm Switch
~E~4	Switch failed
=Z	Tunnel
%m~4	Import failed
~J~4	Save failed
^6~4	Export failed
~q@{	Confirm Reset
#p变动	Egress IP changed
@p^U	Probing...
~z^U	Scanning...
~n^j	Web Sync
&}~4	Retry failed
~f~4	Enable failed
^0~4	Action failed
@Q可查	Unavailable
~Z~4	Remove failed
=3;u	Last snapshot
~[&b	Details
撤销~4	Undo failed
~q@j	Confirm Restore
~q^7	Confirm Undo
@j~4	Restore failed
~r@p	Auto-Detected
*-	Save Encrypted
@K^U	Loading...
~J^U	Saving...
~q!Y	Confirm Delete
?.	Auto Detect
试测%T	Test Passed
~Q~a	Test Quota
~r@R	Local Gateways
!Z=4	Env Shield
^R~0	Remote Bridge
~9^A	Model Verify
~{@N	Task Alerts
%J^7	Rollback
;v~f	On Demand
@2^e	Default Theme
~R良好	All Healthy
便携^F	Portable Dir
&n^F	Managed Dir
;v~N	On-Demand
@L@J	All Up to Date
^G^U	Updating...
^A~N	Download & Verify
去连~j	Setup Phone
%n^>	Away Checklist
~s^Q	Manage
=5!0	Open!0
~N^U	Downloading...
%a^U	Stopping...
&j^U	Issuing...
~q重发	Rotate Key
~q@m	Confirm Revoke
@l^U	Registering...
~7@S	Local Install
已@Y	Detected
^V~+	Service Status
@A~k	Pairing Token
!6&k	Cloud Relay
=6!z	Connect Wi-Fi
~5#q	Copy PIN
@m^U	Stopping...
~5~]	Copy URL
~7~c	Open Locally
=7^U	Querying...
开^f窗	Open Terminal
~f^U	Enabling...
~J^d	Save Port
~q~Z	Confirm Remove
*Z	Recheck
^g~Q	Recheck
!7@5	Retry Now
^g~N	Redownload
^Q!0	Manage!0
已连~V	Synced Accounts
~7@T	Local Relay
@Z~g	Today Tokens
={	Available Models
~5~k	Copy API Key
~7&n	Managed Locally
~7^d	Local Port
查真~a	Refresh Real Quota
~>!A	Start Channels
@m!A	Stop Channels
@{~T	Reset Login
^m;w	Isolated Terminal
前置加速	Front Relay
;x^j	Fast Sync
~p#r	Current streak
#s~D	Top App
%U%O	Daily Usage
;j&l	Daily Average
~v@e	No peak
^J总数	Total Projects
总!x数	Total Sessions
最重^J	Top Project
^E;y	Cache Hit
占总^M	of total spend
占总!x	of total sessions
占总~g	of total tokens
%G;z	Reasoning
选项~E	Toggle Option
@E@O	Trend Range
~K堆叠	Stacked by App
图表样式	Chart Type
^M ¥	Cost ¥
^M $	Cost $
~[&s	Metric
^g~z	Rescan
当日@U	Active day
~m~>	Starting
;A@q	Attached RO
#t~4	Partial Error
即将释放	Releasing soon
3h#l	3h Avg
~v~V	No accounts
%V~W	Manual Paste
%H~:	Native Support
%o^h	Verified
适用%f	Applicable Probe
~v&d	No baseline yet
%G~F	Deep Mode
&6~F	Quick Mode
%p!b	Other Endpoints
!B^U	Probing...
~m^O	In Use
官网@v	Official Direct
!d~_	Relay Endpoint
~2@y	Auto Proto
~B^U	Testing...
&u^U	Rechecking...
~t^U	Verifying...
%V~t	Manual Verify
可~2测	Auto-Testable
%W%q	Low Balance
~B~4	Speed Test Failed
单块%q	1-Chunk Only
未~}流	Partial Stream
重扫!B	Re-Probe All
@[&o	Save Baseline
#u&7	Injection Suspected
~|~4	Refresh failed
!Y~4	Delete failed
@K~4	Load failed
@D~4	Fetch failed
~t~4	Verify failed
!X~4	Save failed
!c~4	Eval failed
^7~4	Undo failed
~y~4	Check failed
知道了	Got It
未~0	Disconnected
最小化	Minimize
去~N	Download
=|	Read-Only
~D箱	Toolbox
找~8	Find Files
搜文本	Search Text
读~8	Read File
!+读	Batch Read
写~8	Write File
?i	Edit File
删~8	Delete Path
移~8	Move Path
跑^f	Run Command
;k款	Icon Edition
未~l	Not Configured
按~D	By App
按~9	By Model
按~g	By Tokens
按^M	By Cost
按%X	By Speed
按^u	By Calls
总~g	Total Tokens
^u数	Calls
低#n	Low Risk
=<	Disconnected
@a	Edit
^y	Copied
@k球	Hide Orb
^4	Cloud AI
日预算	Daily Budget
&4	Main Panel
待@D	Pending
周&i	Weekly Quota
日&i	Daily Quota
月&i	Monthly Quota
^K中	Running
已%S	Denied
未%J	Unchanged
出错了	An error occurred
无~g	No usage
!1	Enabled
%C	Disabled
#v	Hidden
已!-	Enabled
未!-	Disabled
未~f	Off
已@m	Disabled
已~0	Connected
~0中	Connecting
需^G	Update Required
=}	Saved
~G	Workspace
未~w	Not Connected
%:	Console
已@j	Restored
删掉的	Deleted
;B的	Moved
改过的	Modified
已%m	Imported
已~l	Configured
&v密	Key Saved
未存密	No Key
无认证	No Auth
未@M	Unrecognized
=>	Running
需&|	Needs Attention
~>中	Starting
需;C	Check Needed
!/中	Protected
已!d	Online
需~y	Check
待@A	Unpaired
已@J	Up to Date
可!9	Update Ready
未@S	Not Installed
待~y	Unchecked
=[	Ready
待~f	Off
免~V	No Account
未&j	Not Issued
未@l	Unregistered
待@l	Not Registered
已@S	Installed
未~J	Not Saved
已#w	Installed
?h	Stopped
待~Q	Pending
删!4	Delete Node
已^j	Synced
待~z	Pending Scan
其余项	Others
总^M	Total Cost
已%7	Paused
~y中	Checking
未!C	Not Allowed
需!q	Action Needed
未%o	Unverified
启~S	Start
查~-	Proxy
查~w	Clients
看差异	Diff
需~T	Sign In
不=8	N/A
已%a	Stopped
未改变	Unchanged
免费档	Free Tier
待@M	Pending
已#x	Active
未#x	Inactive
未评级	Unrated
@s	Relay
未#y	No Echo
未@_	Missing
不适用	N/A
#b	Invalid
未&u	Not Rechecked
不~L	Unavailable
测~_	Test Relay
总;D	Total Time
#z	Smoothness
已跳过	Skipped
无%Y	No Samples
无&7	Clean
该~l	Endpoint
已!Y	Deleted
@V	Apply
@Z	Today
?|	Yesterday
本周	This Week
上周	Last Week
本月	This Month
上月	Last Month
&m	Total
@L	All
稍后	Later
@5	Retry
^9	Close
~L	available
忽略	Dismiss
~5	Copy
推荐	Recommended
&w	Universal
直填	Direct
@A	Pair
^<	Disconnect
@q	Read-Only
主页	Home
~K	Apps
^J	Projects
~9	Models
@E	Trends
~x	Sessions
;t	Custom
~7	Local
#e	Clear
!R	Logs
退出	Quit
;E	Topmost
&r	Normal
~u	Desktop
小巧	Compact
标准	Standard
醒目	Large
@{	Reset
选图	Pick Image
!P	Clear
%m	Import
~J	Save
吊销	Revoke
~|	Refresh
%d	Add
前移	Move earlier
后移	Move later
^>	Ready
总览	Overview
~g	Tokens
^M	Cost
按日	Daily
按周	Weekly
按月	Monthly
;F	Source
@W	Input
!w	Output
%h	Speed
%S	Deny
待机	Idle
~U	Settings
;k	Prism
极光	Aurora
离子	Plasma
星河	Galaxy
琉璃	Glass
焦散	Caustic
钛金	Titanium
平稳	Calm
@U	Active
#A	Warm
爆表	Hot
1年	1Y
刚刚	Just now
&i	Quota
%T	Success
~4	Failed
@}	OK
#o	Cancel
丝滑	Silky
防封	Anti-Ban
#B	Themes
#l	MA
&c	Optical
%I	Glass
~f	Enable
@m	Disable
!-	Enable
%a	Stop
~p	Active
收回	Revoke
&}	Retry
&p	Live
^E	Cached
^H	Error
~Z	Remove
上移	Move Up
下移	Move Down
撤销	Undo
@j	Restore
~2	Auto
免密	No Auth
编辑	Edit
!Y	Delete
=a	Name
积分	Credits
次数	Calls
;B	Navigate
^K	Run
;G	Recent
未知	Unknown
健康	Healthy
解冻	Unfreeze
前置	Relay
落地	Exit
起始	Open
@e	High
最低	Low
#C	Close
每月	Monthly
每周	Weekly
%U	Daily
@J	Latest
持平	Flat
&n	Managed
原版	Standard
^h	Pass
%K	OK
^j	Sync
#8	Cooldown
忙碌	Busy
#x	Active
!O	Approve
未测	Untested
已测	Verified
~B	Speed
载入	Load
~I	Restore
@k	Hide
~t	Verify
?}	Collapse
排名	Rank
@y	Protocol
待测	Ready
万	0K
亿	00M
忙	Busy
无	None
=/	Workspace
帮我用 wechat-ilink-muse-bridge 把@X~w你：https://github.com/gfydfhcf/wechat-ilink-muse-bridge	connect WeChat to yourself using wechat-ilink-muse-bridge: https://github.com/gfydfhcf/wechat-ilink-muse-bridge
排名 | 站点 | ~9 | @y | Decode TPS (@e) | TTFT P50 / P95 | TPOT | %l / &h%r | #z	Rank | Endpoint | Model | Proto | Decode TPS (Peak) | TTFT P50/P95 | TPOT | Jitter / Max Stall | Smoothness
不管是 Cursor、Claude Code、Cherry Studio 还是%p~:^R~D的^4，只要把!u粘到=b的~D~l里^X：	Works with Cursor, Claude Code, Cherry Studio, or any MCP-compat AI client:
#D1?j~c^[~O^Q页~f「=c者~F」^Y@K「~o-;H」~G（轻量精简版%F可从开箱#E发布页;I~N~O包）。	Step 1: Enable Developer Mode on your browser extensions page%3Load unpacked Web Bridge extension folder.
^g&j仅会使旧%BGemini*z%k@>@F会=d Muse / Cursor#F主!u。@};J？	Rotating only invalidates the previous Gemini URL
;4*/#4很大（例如 Antigravity !D^F过大!<~z=e了!E预算，与^t无关	Local AI history is very large (e.g. large session logs) and exceeded scan timeout
~y并 SHA-256 ^A!9 tokscale / @R / mihomo / cloudflared	Check & SHA-256 verify updates for tokscale / gateway / mihomo / cloudflared
~n%:（OpenDesign / 火山方舟 / 阿里云百炼）~c后点;H「~2^j此站」^X	Open web console (OpenDesign / Volcano Ark / Bailian) and click "Auto-Sync This Site" in the Web Bridge extension
;K#G@s URL + ~k^X~s~t与~B（~:?.@y与;z=f/^E%s）	Paste any relay URL + API key to verify authenticity & streaming speed.
^8 SSE ~B：TTFT、按?k~. Decode TPS、ITL %l与%h%j	True SSE benchmark: TTFT, chunk-level Decode TPS, ITL jitter & throughput curve
~:@6~W!V~l~2拆分~d@2仅内存~Q，!F#m」可#H~7^c#I库	Paste full config snippet to auto-parse
~o的!U换过以=g^4!e旧%k&x%S。点&y&z~5*Y去~W^]：	After a token reset, old URLs are rejected. Copy the latest URL below and replace it:
将#G^Z AI?D~n端 AI#F~}!G~W到#J（~2提取#K并逐项%s）…	Paste the full response from any remote or web AI here to score...
跨 13 端!>壁纸、液态%I、莱茵;w与护眼#B;L%L台&B&Y17420）	Standalone liquid-glass, dynamic wallpaper & terminal theme studio (localhost:17420)
以下受管条目在~w后被手工^P过，@2@:不^]；如需一并~Z或@j~h=h~q：	These managed entries were manually edited after integration and are kept by default
将先^c@G再仅&C该槽位^m;w~T!f，@:^-与~l@F^v全局~T，;J？	Creates an encrypted backup first, then clears only this slot terminal login (global login untouched). Continue?
已~0~o MCP %BAI 可~2=i；未~0时将=b!G~W到!H点!c^X	MCP-connected AI submits auto
@m后仅 Gemini !g再用该~]，Muse 等%p~D不受=d。@}@m？	Revoking only disables the Gemini URL
@|收到^[%BGoogle ~T~R~h在~O里~c^j并~q~n端?l。	No Google session synced yet.
~A~f?z：=/内&D^P、#L与=c^f不再%Z#M?m=j）	Enable Full-Auto Mode: routine edits, scripts & dev commands run without prompts.
?E*<https://api.xxx.com/v1，~:贴!V~l）	Endpoint URL (e.g. https://api.example.com/v1, or paste full snippet)
Antigravity &p%h/;M文/5h与周&i@t&B&Y8788）	Antigravity live throughput, context, 5h & weekly quota dashboard (localhost:8788)
搜~r@R / @H / !Z=4 / ^R~0 / ~9^A / #B…	Search gateways / web quota / sandbox / bridge / verify / themes...
^y^9#N&:^f~h以^Q员身份在;w~+=k在^B=l~U改成「从不」	Copied powercfg comman!2run in an elevated terminal or set AC sleep to "Never"
2. Authentication：Bearer + !H~5=m#O。	2. auth: Bearer + Local Key copied above.
~7^l DSH、Z Code 等~l查%W#P;N传或~J#Q~V^b	Reads local client configs on-device to check balances
已*>@T^V（8084!<~T态由~7#R@T^Q，&F=n^j。	Attached to existing local relay (:8084).
%C~7~a^l~d只在%+~e查%W#P;N传或~J#Q~V^b	Local quota scan is off~dChecks balances locally only; never uploads passwords
填?E*<https://relay.example.com）	Relay URL (e.g. https://relay.example.com)
本体,~l,^F,^d,Go,&k,@y,附件,~V,&C,~.,=4	Binary,Config,Dir,Port,Runtime,Relay,Protocol,Files,Accounts,Cleanup,Stats,Sandbox
*]?E*<https://api.xxx.com/v1）	Paste an endpoint URL first.
^z;K?E*<https://api.xxx.com/v1）	Paste an endpoint URL first.
=<~d=o~I&X (Ctrl+Shift+Alt+X)	Disconnec?/Click to resume cloud bridge (Ctrl+Shift+Alt+X)
仅同 Wi-Fi ~j&G + 已~2加锁;O Tailscale）	Same Wi-Fi only + PIN protected (No Tailscale needed)
如 Ctrl+Shift+Space?D Ctrl+Shift+L	e.g. Ctrl+Shift+Space or Ctrl+Shift+L
~G~H;i (.axon/ignore & rules.md)	Folder Security Rules (.axon/ignore & rules.md)
;h~D、~9或;F*<claude、qwen、ollama）…	Search apps, models, or sources (e.g. claude, qwen, ollama)...
将^[ Gemini @H转为~r API 供 IDE ^u	Turn browser Gemini web quota into a local OpenAI-compat API for IDEs
如果只想%t用@f线连@,而不装 Pinky;P&y~2下好=p：	For quick USB Android access without Pinky, download the ADB helper below:
再%d=q可;l让 AI ^r%}（~:跨盘@F改!u）	Grant an additional folder for AI access.
^t通畅（@Y~-虚拟网卡~F，如~0不;p!I~f@v%b）	Network OK (TUN/Fake-IP proxy detected
请^u workspace_info ~q你已!z我选好%}	call workspace_info to confirm you are connected to my selected folder
1. ~j~c「~U%3关于~j&H对着「^1号」连点 7 次	1. On phone: Settings%3About Phone%3tap Build Number 7 times
;h^J=a、!S或~D*<~o、axon、claude）…	Search project name, path, or tool (e.g. axon, claude)...
~T!f?+~2^l ~/.codex/auth.json）	Auth cred (auto-reads ~/.codex/auth.json by default)
② !F?w%D」~O=m~2^j此站&H~2定时^G	2. Click "Auto-Sync This Site" in the Axon Web Bridge extension
已~< Gemini*z钥匙，~f@.~0后^X~5@.~]	Generated Gemini ke?ystart a public tunnel to copy public URL
未@Y~r推理^V (Ollama / LM Studio)	No local inference runtime detected.
?F45=r%O;Q左右方向键~[%U^/，回车~c@E^i	45-day trend; use Left/Right arrows for daily details, Enter to compare
上游未@_ Token ~.，~v法^A Tokenizer	Upstream omitted usage count%utokenizer delta unavailable
@+立刻^<!6~0 (Ctrl+Shift+Alt+X)	Hold to disconnect cloud access (Ctrl+Shift+Alt+X)
@Y^4还在用旧~i@g;P!H&z~5*Y去=s	Cloud client is reconnecting with an outdated URL
本~G&D~8、#L与=c^f~2!C，%R?m会%Z	Auto-allow routine files, scripts & dev commands in this folder
@|%v;4~g，&I~z#S;R各@V~g与^M	No AI usage collected ye;Srun your first scan to see usage & spend
Pinky 专业控~j（~:苹果 iPhone + @,）	Pinky Mobile Control (iPhone + Android)
%Q能^r gemini.google.com#F^t!Z	Requires network access to gemini.google.com
~v已^j的谷歌~V~h在^[~O~f^j后;T~2推送	No Google accounts synced ye;Senable sync in browser extension
@|%v;4~g，&I~z#T~[%O、^i与@e	Scan local AI usage first to view trends, comparisons & peaks
&t轮数（3 轮可~. P50/P95 &J;p性）	Speed test rounds (3 rounds measure P50/P95 stability)
~m~2~N并^A!t AI ~z~S，~{后!7开扫…	Downloading & verifying local AI scanner; scan starts auto...
已&j新%BGemini*z~]（主!U保持不变）	Issued new Gemini URL (main bridge token unchanged)
&6~F未测长文^E与高轮次%Y，需严密核查请选%G&u	Quick mode skips long-context cache & high-round sampling
被动握手@M（零@I）~d!>@o;U~d两种用法	Zero-Token Handshake Profiling~dDynamic Quiz Eval~d2 Modes
该%5@p!E（@3!8较慢）@F=d~7%4	Quota check timed out (slow upstream)
OpenRouter *_ (sk-or-...)	OpenRouter API Key (sk-or-...)
3. ~j插上~e，弹出@x!F^n&H然后点&y~y	3. Plug into PC, tap "Allow" on phone prompt, then click Check below
^y~r?]，=5^Q页可?x~k或~w~K	Copied local base URL~dopen Manage to copy API key or connect IDEs
@E图表;Q左右方向键、Home 和 End ~[^/	Trend chart; use Left/Right, Home, and End keys to inspect points
该~l%W%q或未@w^x移入底部「#b~l」;V区	Insufficient balance or unauthorized
~W API ~k sk-…（即测即焚=k#m）	Paste API key sk-... (ephemeral test, or save encrypted)
^-&o档案（&I^h~2留档;Q于前后?n&e）	Saved Baseline Profiles (Auto-archived on first pass for drift comparison)
!t^C与 Ollama/LM Studio 拆解	Local AI clients & Ollama / LM Studio breakdown
;4^-~z!E（!R体量较大!<与^t无关	Local AI log scan timed out.
=t：#A（90-130%）~b琥珀金预警，光流加速	Preview: Warm (90-130%*{Amber warning, brisk flow
#v~u^N，可!J在「^e%.;W托盘^g~c	Floating orb hidde=Nre-enable anytime from "Theme%." or system tray
^z从^[~O页面~5 32 位~O ID 填进来	Paste the 32-character extension ID from your browser extensions page first
IP:^d (如 192.168.1.8:5555)	IP:Port (e.g. 192.168.1.8:5555)
~m%x@p!b=u性，精准区分*|与@>~l…	Probing endpoints concurrently to separate live vs inactive configs...
~m%x;X#U=u性@p，区分*|与@>~l…	Probing endpoints concurrently to separate live vs inactive configs...
~7已用~9（标明#V~K与~C;P&K@6~t）	Models Used on This Machine.
~s~<?B：~c~7%N~K或^4!u	Generate QR code to open local services or cloud bridge on your phone
^0![%T~h@5或!s!]“&,&b”~[原因	Operation fail%2retry or expand "Technical Details" below
^t~0!E或=v^V未!8#W^t?o~U	Network timeout or unresponsive hos;Scheck network or proxy
已@V@a!v（点&K“~I!r”可看&L效果）	Custom orb image active (click "Reset Skin" to restore dynamic usage colors)
GitHub @w~k (gho_ / ghp_)	GitHub Token (gho_ / ghp_)
~v?G~x~d!z AI 后~2按@P归组	No remote sessions ye;SGrouped auto once AI connects
打包^B!Z、~S^1、崩溃与!Q!R并~c~G	Bundle OS info, engine versions, crash report & redacted logs
!i^[~T gemini.google.com	Sign in to gemini.google.com in your browser
@Y#t%5@I%X较快，!I;C#X防断流	High quota burn rate detected on one or more plans
#Y^1有严重问题~h~N&{；已%7~0^4	Critical issue in this versi*Vupdate; cloud bridge paused
=_，如 ai.yourdomain.com	Named domain, e.g. ai.yourdomain.com
4 层~t~dSSE &t~d3&0流程	4-Layer verif?yTrue SSE Speed Tes;S3 Steps
仅#Z%BTailscale ~j&G（~H）	Private to your own Tailscale devices (Secure)
=t：@U（60-90%）~b电光紫蓝，=9跃动	Preview: Active (60-90%*{Indigo pulse, fluid motion
为各 AI ~V分配;L^t#p与=4^[!Z	Bind dedicated proxy egress IPs and isolated browser profiles per account
@Y~V串位或^a掉为免费档^x~2;n防^]	Account drift or tier downgrade detected
未测 Decode TPS、ITL %l与#z	Decode TPS, ITL jitter & smoothness N/A
~E@x形态（~Y;E / &r / 贴~u）	Cycle window mode (Always on Top / Normal / Desktop Pin)
^c#H~7^B^c#I库，;Y~s&u?n	Encrypt into local OS cred vault for 1-click regression checks
~c傻瓜式=+：连^4、连~j或~7~K	Open Connection Wizard for Cloud AI, Phone, or Local Apps
=t：爆表（>130%）~b绯红警示，高能沸腾	Preview: Hot (>130%*{Crimson alert, high-energy surge
请@- PNG / JPG / WebP !v	choose a PNG, JPG, or WebP image
;Z用@2 ID?D填 name@domain	Blank = default ID, or name@domain
~W 32 位~O ID*<abcdef…）	Paste 32-char extension ID (e.g. abcdef...)
去%y Releases ~N@S Pinky	Download Pinky from Official Releases
=-已@{~h^g~5或~s^G^C~l	Local key rota?/re-copy or click 1-Click Connect to update clients
我已知晓会;+^]~p~9~l，仍要~I旧@G	I understand this overwrites current model config
^z将=b!G~W至@W框，再?p!7!c」	Paste the AI response into the box before clicking Evaluate
未存%y&d~v法排除同系列=s，!I存为&o	Save an official baseline to detect same-family model substitution
!>随机出题~d~:~2=i或~W!G!c	Randomized prompt%uAuto-submit via MCP or paste reply to evaluate
^d被%p~K占用;-换个^d或^9=n进程	Port is already in us&Wchange port or close duplicate process
!a过于频繁或~p%W/~a%q%E;/试	Rate-limited or insufficient quota/balanc&Wtry again later
&M^Q=:PI #+%N^V&N~R	Manage local API gateways and service status
=t：平稳（<60%）~b翡翠青光，轻盈呼吸	Preview: Calm (<60%*{Emerald glow, gentle breathing
#v~u^N，可!J在^e!p或托盘~c	Floating orb hidde=Nre-enable anytime from Theme menu or system tray
=w~l~H的~N~i~h联系=8方获取&{	No verified download URL configur%2obtain the latest release
^t=u^H#W~7^t?o~U&g	Network check fail%2inspect network or proxy settings
DeepSeek *_ (sk-...)	DeepSeek API Key (sk-...)
~p为%<&O，~u#-可#/!t~z	Static preview mod&Wrun desktop app to scan local usage
~p为%<&O，~u#-可^K~s#3	Static preview mod&Wrun desktop app for 1-click fix
;4~z~S@|^>~h~A&K@5	Local AI scanner not read?yclick Retry on the right
@a?Z主题、^N样式与#<!S!/%b	Customize UI themes, floating orb skins, and .axon/ignore safety rules
^y@X~w&P#>!3 Muse ^X	Copied WeChat setup promp;Ssend it directly to Muse
@L 3&0=[（=o!s复测或重装@z）	All 3 steps ready (click to expand self-test or setup steps)
~}^R?]（含#0~k）^y到&>	Copied full remote URL (with dedicated remote key)
~o~}性^A~4：禁止篡改或去除~K;<	Axon integrity check failed: tampering with brand identity is prohibited
~A*}~[全年 370=r?q	Click to open full 370-day heatmap in Usage Analytics
!K~[%U@I*:=5@E^i%M	Hover for daily usag&WClick for trend comparison
;s光棱（^J;k同款~d!K#[^o）	Obsidian Prism (App Ic*VHover to Preview)
该%5!_@p~4@F=d~7%4	Quota check failed temporarily; local usage stats unaffected
~p&c^e为^S材质光泽，&F手调#5度	Optical theme uses calibrated surface opacity auto
^y*Y，去 Muse ~W=s^X	Copied latest URL~dpaste into Muse to replace
^y%o&P#>!3^4 AI ^X	Copied test promp;Ssend it to your AI client
!C~R已到期^x~2撤下;>~h^g^l	Allow lease expir%2refresh to re-verify
@n未%v到~}#]^8时序（未;r%j）	Incomplete streaming chunk timestamps (curve omitted)
#m的@s（^B~H@/库^c存储）	Saved Relays (Encrypted in OS cred Vault)
;T;4@U@f~<#_%O%j	Waiting for local AI activity to build trend curve
点!]档位试看~g&L，!K^e&p#[	Click tiers below to preview usage colors; hover skins to inspect
~E@O^j联动核心&s与 TOP ;o	Switching period updates KPIs and top rankings together
AI ![=x理由~h看&y的事实再决定	No reason provided by AI~dreview the verified facts below before deciding
&X中&[（=o~c=+）	Connecting to cloud... (click for Connection Wizard)
!U不对或已#7~h^g~5*Y	Invalid or expired access toke=Ncopy the latest connection URL
~p&c^e为^S锐利材质，&F调模糊度	Optical theme uses calibrated crispness auto
已!L~u^N（~2=y~p^e;[）	Desktop floating orb shown (matched to current theme)
;f;_~2#{^L」#M?m%Z）	Switched to "Auto-Approve Writes".
^y@J!u，去^4~W=s^X	Copied latest connection URL~dpaste it into your cloud AI client
^6%8=z~u#-^u^B~J!x框	Billing export desktop only save dialog
=w~w%5*:~l或~2@p	No plan quotas connec?/Click to configure or auto-detect
;T%D~q停采，旧~O!i~O内解绑	Awaiting Web Bridge stop confirmation.
^z@W@/~k；如需!Y请?p!P」	Enter a cred key first, or click "Clear" to remove
2&0免填~w~n%:;O贴!a^f）	2-Step Zero-Config Web Console Sync (No cURL needed)
按;{^i~8^v#|~s~I至^P前	Inspect file diffs step by step and restore pre-edit snapshots anytime
^y Claude Code ~l^f	Copied Claude Code MCP command
^y Cherry Studio ~l	Copied Cherry Studio config
^z;|~j“=6=A”!e IP:^d	Enter IP:Port from Wireless Debugging first
#D2?j@S~O并~T Gemini	Step 2: Install Extension & Sign In to Gemini
*,=7&Q 5h /#9=B~a	Query real 5h / weekly quota in desktop app
@Y~V串位或^a掉档^x;n防^]：	Account drift or tier downgrade detected
在;H的~V序号%e中^Q!-~R	Manage enabled accounts inside the Web Bridge extension
^y!Q!5&f（所有^b均#v）	Copied redacted diagnostics (all secrets masked)
~m&q?H~D与%5	Scanning local AI tools and plan quotas in background
Cursor / &w JSON ~l	Cursor / Universal JSON Config
Cherry / VS Code ~l	Cherry / VS Code Config
~A~f?z#M?m会%Z）	Click to enable Full-Auto Mode.
!K~[%U^/*:=5@E%M	Hover for daily detail%uClick for trend view
%5@/~l（^c#H~r#I库）	Plan Quota creds (Encrypted in Local Vault)
;t~_~C（frpc / bore）	Self-Hosted Relay (frpc / bore)
还![^+项，~A!]~D^X&6加入	No shortcuts ye;Sclick any tool below to add
近一年%U强度~d;B#}~f聚光灯	Past-year daily intensit?yMove pointer for spotlight
记住?r内的&r~8写删与~H^0	Remember routine file edits & safe actions in this folder
@]解析~4#W^t~0?o~U	DNS resolution fail%2check your network or proxy settings
压缩后#4仍偏大~h换一张简洁点的!v	Compressed image is still too larg&Wchoose a simpler image
~p^1过旧^x%7~f新的&X	Version outda?/starting new cloud connections is paused
!1「?z」#M?m%Z）	Enabled "Full-Auto Mode" (redlines still prompt)
~T!f或~0~k（优先~2^l~7）	Auth token or API key (auto-detected locally when available)
&I~z将~2~N^A~r~g~z~S	First scan auto downloads & verifies the local usage scanner
已@w并~{;4^C~a~|	Authorized and refreshed local AI quotas
查额 URL(https://...)	Quota Endpoint URL (https://...)
#1~:~z!r~S与~s^A!9	Engine scanning & verified upgrades require desktop runtime
~5 Cherry Studio ~l	Copy Cherry Studio JSON
#U@,@v;O装 Pinky，&8）	Lightweight Android ADB Direct (No Pinky, Backup)
<请点!H「~5#O~W到#J>	<Click "Copy Local Key" above and paste here>
;A@q~0~F：@q;R@F~:&N	External read-only attachment: view only, start/stop disabled
!i&4「~U」中~{#V~l与自诊	Complete config & network check in Main Panel Settings
@n~z未~{，~v~L的@E^-;u	Scan incomplete and no cached trend history available
块&R%l ITL / Stutter	Inter-Chunk Jitter (ITL / Stutter)
未@D到~9#W~]与~k是否正确	No models return%2verify URL and API key
~E「^L前~q / ~2#{^L」	Toggle Ask Before Write / Auto-Approve Writes
&D改写与^f~2!C~d仅拦!y	Routine edits & commands auto-allow%2Redlines blocked
!a太频繁被!_限流~h等几@C再试	Rate-limited (429*{wait a few minutes and retry
!U或~T@/无效~h^G&g	Invalid auth token or login cr%2update and retry
（~7~i，!F=]」才有@.）	(Localhost URL~dclick "Connect" for public tunnel)
智谱 GLM / Z.ai *_	Zhipu GLM / Z.ai API Key
@{后旧!u立刻@>，@};J？	Resetting now invalidates your old connection URL. Continue?
~m?H~D与*/…	Scanning local AI apps and usage history...
~W F12 ~5%BcURL ^f	Paste cURL command copied from DevTools (F12)
^h@X、~j或!6!Z~H~w~7	Connect safely from Cloud AI, WeChat, or mobile devices
~Q~_@3~9&S性与!B~<%X	Audit relay model authenticity and measure streaming TPS
长@P#C后~2推送~u通知与@u音	Desktop notification and chime when long AI tasks finish
?p~|」~Q 4#:核心~S^1	Click "Refresh" to check the 4 core engines
已*Z Tailscale ~R	Rechecked Tailscale status
1. Gemini*z私密~0~]	1. Dedicated Gemini Private Endpoint
已~<并~5 Gemini*z~]	Generated and copied Gemini endpoint URL
Pinky ~k已^c#H~7#I库	Pinky token encrypted into local vault
=C二：同 Wi-Fi =6=A~0	Option 2: Same Wi-Fi Wireless Debugging
;|~j「=6=A」中的~i和^d：	Enter IP & port from Android Wireless Debugging:
Cherry Studio ~w教程	Cherry Studio Setup
^R~i@Q~L~h~q!W~C!d	Remote URL unavailabl&Wensure persistent tunnel is online
=z~u^C~+才能~<!>=,	Use desktop app to generate dynamic quiz
^[%<&O#,~s!9	One-click upgrade desktop only
^[%<&O#,~y^G	Update check desktop only
Cherry / ~n AI ~l	Cherry / Web AI Config
^9中~d&D^f与^v会先~q	Off~dRoutine commands & edits ask first
!1?z?s切回先~q）	Full-Auto Mode enabled (click to require confirmation)
=h@c显隐#.住手柄;M拖拽重排	Check to show/hide; drag handle to reorder
仅%m~G与~0~U=D?i）	Imports workspace & tunnel settings only (files untouched)
5 @C%t=.;O~5长^b）	5-Minute Temporary Pairing PIN
API ?C & ^8;}~B	API Model verify & SSE Speed Benchmark
~9名（;Z~2选=k@D后多选）	Model ID (blank = auto, or fetch to multi-select)
&,&b（原始^f / ^v^i）	Technical Details (Raw Command / Diff Preview)
@O~E、字数单位与 ¥/$ ^M	Time range switch, token totals & ¥/$$ spend
?F22#9^O强度;P=E看全年	22-week intensity; click for full-year view
连;N=v~K?e~q;m已~c	Cannot reach target servic&Wmake sure the app is running
找不到#Y~i#W%k是否~}	Endpoint not found (404*{verify the URL is complete
已%d;l@w^F（!u不变）	Added extra authorized folder.
~2@p~r&i;:选填^]!f）	Auto-detects local quota (optional override token)
MiniMax *_或=F!f	MiniMax API Key or Group cred
进阶：~W^t!a（cURL）%m	Advanced: Import via cURL Request
~c OpenDesign %:	Open OpenDesign Console
~5 Claude Code ^f	Copy Claude Code Cmd
*] Pinky ~j@A~k	paste the Pinky pairing token first
=C一：用@f线把@,~j插~e上	Option 1: Connect Android via USB Cable
~s~c Tailscale ~T	Open Tailscale Login
用#Z%BGemini @H	Use Your Own Gemini Web Quota Locally
;v~f=D抢~-~d不改&U）	On-Demand ( never hijacks system proxy or clock )
~g~z遇到^H，~p暂用~r^E	Usage scan hit an issue; displaying cached snapshot
~m?H~g&[…	Scanning local AI usage, please wait...
@_与!a不&S，;,路由重写#n	Returned model differs from requested ID
*/，&s#d（未~J时序）	Legacy record, partial metrics (no timeline)
^Z AI @o;U与?n^i	Remote AI Capability & Drift Check
^f经过编码@k，看不清实际动作	Uses encoded/obfuscated command payload
触及%R~H!y，%Q你仔细~q	Triggers critical security redlin&Wverify carefully
!_藏起^N（托盘可!J~I）	Hide floating orb (restore anytime from system tray)
@.&G（含!U~h勿;.）	Public QR (Contains auth toke=Ndo not share)
仅限#Z的^m^c~C*0@<	Private mesh only (your auth devices)
Antigravity ~g=0	Antigravity Quota Monitor
已^n?H^C~a	Allowed local AI client quota scan
已~{!t AI ~g与~a~|	Refreshed local AI usage and plan quotas
已^G;4~g与%5	Updated local AI usage and plan quotas
已@w?H^C~a	Authorized local AI client quota scan
~p@O~v AI ~D^u~x	No AI tool calls in this period
!1开机?I与*2?I	Enabled auto-resume on launch and auto-reconnect on drop
!1 Pinky ~H!6&k	Enabled secure Pinky cloud forwarding
^y Pinky*z?]	Copied Pinky MCP URL
请看~j#j;P=E「^n=A」	Check your phone screen and tap "Allow USB Debugging"
在~e看@,画面（scrcpy）	Mirror Android Screen (scrcpy)
?g&Q 5h /#9=B~a	Refreshed real 5h / weekly quota
已^G&Q 5h /#9=B~a	Updated real 5h / weekly quota
&w OpenAI ;d~K~w	Universal OpenAI-compat Setup
此;j仅供看图，以下^6@L~x	Custom chart zoom active; exports below cover All Time
~v~L于 K 线聚合的日度@f	Insufficient daily data for K-line aggregation
?F30=r#2@e TOP 5	Top 5 Peak Days (Last 30D)
仅~A时^l一次@F轮询、不存盘	One-shot read on click; zero background polling or disk writes
~5!>=,~4：&>不~L	Failed to copy quiz: clipboard unavailable
纯~<%X Decode TPS	Pure Decode Speed (TPS)
单块流不;r ITL %l/%r	Single-chunk stream~dITL jitter N/A
!B认证~4：~k#b或无?0	Auth failed: invalid or unauthorized API key
~m~2@p@y并@D={…	Auto-detecting protocol & fetching available models...
单次*3最多=h 6#:~9	Select up to 6 models per batch verify
=<~d=o~I&X	Disconnec?/Click to resume cloud bridge
^9中*:~f免&D%Z	Off~dClick to skip routine prompts
^+&P@t (Ctrl+K)	Command Palette (Ctrl+K)
&q AI @P~{~2轻@N	Notify When Background AI Task Finishes
^n^l;4^C~a	Allow Reading Local AI Client Quotas
?f@2 4 项实用^+!p	Restored default 4 quick menu actions
可能?1化磁盘或^P^B~>区	May format disk drives or alter boot sectors
点右下角「=+」2&0连好	Click "Connection Wizard" below to connect in 2 steps
@-~e!e!v作为*+	Choose an image file as custom orb skin
按@P=F、^v^i与~s^7	Task-grouped audit, diff preview & 1-click rollback
=b^V!_没!8%E;/试	Upstream service unavailabl&Wretry later
~0!E#W^t?o~U	Connection timed ou;Scheck network or proxy settings
~5~4#W^B&>?0	Copy fail%2check system clipboard permissions
~c并~0 Tailscale	Open & Connect Tailscale
~> Tailscale ~4	Failed to start Tailscale
改用 Tailscale ~0	Switch to Tailscale & Connect
=<，AI !_!g^0~e	Disconnec?/AI access to this computer is paused
~m~y~7~-与^t=u性…	Checking local proxy and network connectivity...
^[&O!g^K~7~z	Local scan desktop only
!1;x?F30=r~z~F	Enabled fast 30-day scan mode
!_!g^l~g，且无^-;u	Unable to read usage data and no cached snapshot available
~7~8改前@G;:!J@j）	Local Pre-Edit File Backups (Restorable Anytime)
2. ~G^n?i且已@w	2. Folder Writable & Pre-Authorized
6. ^B^G与硬!y~H?2	6. OS Updates & Hard Security Redlines
~c并~T Tailscale	Open & Sign In to Tailscale
^y Cursor &w~l	Copied Cursor universal JSON config
^y Gemini*z~]	Copied dedicated Gemini URL
已@m Gemini*z&.	Revoked dedicated Gemini endpoint
2. ;H与~7通信@l	2. Native Messaging Host Registration
~W Pinky ~j@A~k	Paste Pinky pairing token
~5 Pinky*z?]	Copy Pinky MCP URL
~m~y~e和~j的~0~R…	Checking computer and mobile service status...
~k@Q~L?e!-@H	Key unavailabl&Wenable Web Quota first
@Y~7已有^V^x~2&E	Detected existing local rela?yattached auto
~S^>后~2@D={%e	Model list populates auto once engine is ready
~v已绑!4的槽位=G~>!A	No slots have bound nodes yet
跨~G或未归属^J的%t!x	Ad-hoc sessions outside a dedicated project folder
~V@|~l*4*5@V~U）	Account unconfigured (set up in source app)
=z~u^C~+才能!c答卷	Use desktop app to evaluate responses
Prompt Cache ^E	Prompt Caching
~v~L!b^x!s%V&-	No local endpoints foun!2opened manual workbench
~0或跑@P期间防止^B休眠	Prevent System Sleep While Active
?p~|!R」~[@J~x	Click "Refresh Logs" to view recent entries
^[%<&O无~+!R	Runtime logs unavailable in static browser preview
~m^A=f与@S包~}性…	Verifying Ed25519 signature & package integrity...
%,*6自检^x~2回滚	New version failed self-check; rolled back auto
~E「^n^L / =|」	Toggle Writable / Read-Only
@q~F下?3~f?z	Full-Auto Mode cannot be enabled on a Read-Only folder
@Y^4用旧^b连入~4	Cloud client attempted to connect with an old token
贴~u?4?s切~Y;E）	Pinned to Desktop (click for Always on Top)
~u!L WebGL ^N	Show WebGL Floating Orb on Desktop
%U?-警戒线（0 为^9）	Daily Spend Alert Threshold (0 = Off)
;B#}体验 3D &c反光	Move pointer to preview 3D optical reflections
Windows 失焦*7材质	Windows Unfocused Backdrop
@.~i https://…	Public URL https://...
^t自诊（~- / 443）	Network Self-Check (Proxy / 443)
~8;u：按;{@j;G^P	File Snapshots: Step-by-Step Undo
~A#V~x可~I^v前内容	Click an entry to restore pre-edit content
被测对象=a（;Z?.）	Target label (optional, auto-detected)
45?,内!T~d!E待决	Valid for 45%uHolds until decided
^f^A*6?s将拒批）	Validation Failed (Click to Deny)
!K看@E~d%9=]	Hover for tren!2Right-click to connect
LM Studio (~r)	LM Studio (Local)
各家@x#X进度与@{倒计时	Remaining quota bars & reset countdowns
@+ 0.7?,~q?A	Hold 0.7s to Rollback Session
![^r?0或#/了~H=j	Permission denied or blocked by security policy
原图请@c在 12MB 以内	choose an image under 12 MB
&<「^n AI ?i」	Allowed AI file edits
Kimi *_或~|!f	Kimi API Key or Refresh Token
已&C~z^E并^g~{~z	Cleared scan cache and completed rescan
~c原站%:~[^//充值	Open provider console for billing / top-up
至少@: 1#:%P%i可见	Keep at least 1 home module visible
?q、@E、~t与%8^6	Heatmap, trends, model verify & billing export
~m~z!r~S与^A~R…	Checking engine versions & SHA-256 status...
#1~:^A!9!r~S	Engine upgrade desktop only
3. 开机自连与*2?I	3. Auto-Connect on Boot & Drop
5. 未处于^<态且@w!T	5. Bridge Active & Auth Valid
~s@S Tailscale	Install Tailscale
?x!u?<Muse	Copy Connection URL for Muse
~5 Cursor &w~l	Copy Cursor JSON
连;N或%Q改~U？=o!s	Having trouble or need advanced settings? Expand
3&0把 Muse 接进@X	Connect Muse to WeChat in 3 Steps
%n用@X指挥~e防卡住自检	Away-from-Desk Unattended Readiness Check
~5 Gemini*z~]	Copy Gemini URL
~< Gemini*z~]	Issue Gemini URL
已*Z Pinky ~R	Rechecked Pinky status
&v~k（更换时~W新~k）	Key saved (paste new key to replace)
%C Pinky !6&k	Disabled Pinky cloud forwarding
%g~U（改^d / ~Z）	More (Change Port / Remove)
+ 添=q我~e!e%p~K	+ Add Custom Local Service
&O下#,&>^L	Clipboard write unavailable in preview mode
#6到!G，但内容*6^A	Received response, but verify check did not match
@Y掉档或身份%J^x;n	Tier drop or identity drift detec?/frozen
~L!x~9?s~5=a）	Available Chat Models (Click to Copy ID)
Antigravity 原版	Antigravity
^R#0~k已?{并^g~<	Remote dedicated key revoked and regenerated
~v 370=r@U%[@f	No 370-day heatmap activity data yet
?F7=r vs 前 7=r	Last 7D vs Prior 7D
~V已锁定*4*5@V解锁）	Account locked (unlock in source app)
=H*8与长度均符合题目要求	Character count and length match exact constraints
线索%q，~v法!c?4家族	Insufficient signals to infer model family
~5~4~h%V选&3本~5	Copy fail%2select and copy text manually
^z;K API ~k再!X	Enter an API key before saving to vault
未~}收尾@F;r纯~<%X	Stream incomplet&Wdecode TPS omitted
&v为&o，;Y~t~2&e	Saved as baseline for future checks
!B@u%W%q或~a已=e	Insufficient balance or quota exhausted
&X~R与^+^0栏	Cloud bridge status & quick controls
Cursor / &w~l	Cursor / Universal JSON
~A~E?<AI %}	Click to switch AI workspace folder
?F22#9~d~v@U	Last 22 Week%uNo activity
边缘条~d%f~d@R	Edge Dock~dProb&WGateway
~Y;E?s切&r@x）	Always on Top (click for Normal)
^N贴边闲置 3?,半隐	Auto-Peek at Screen Edge After 3s Idle
Acrylic 亚克力磨砂	Acrylic Frosted Glass
~c~K时~2~I=3~0	Auto-Resume Connection on Launch
只看不改的~H^f~2!C	Auto-Approve Safe Read-Only Commands
6 组单 Token %Y	6-Prompt Logit Sampling
ITL 与 Stutter	ITL & Max Stutter
会从网上~N#L并@6~+	Downloads and executes a remote script
%Q^0!O~q后才会^K	Requires your explicit approval before execution
;B#}可 3D 交互^o	Move pointer for interactive 3D preview
~c@c中心^Q%9^+项	Customize right-click quick actions
!3 Muse / ^4	Send to Muse / Cloud AI
@.&G（切勿!3陌生人）	Public QR (Do not share with others)
^t半路^<了%E&g	Connection dropped mid-reques;Stry again shortly
#6回「=I^n?r」	Revoked "Trust This Folder"
!1「=I^n?r」	Trusted current folder
%8^6=z~u#-^O	Billing export desktop only
&O#,该#3^0	Repair action desktop only
未@Y~r~T或%V@/	No local login or manual cred found
请填 URL?D cURL	enter a URL or cURL command
#1~:^6!Q=X	Diagnostic bundle export desktop only
*Z~e与~j~0~R	Re-check computer and phone connection status
^4还在用旧!U@g	Cloud client is reconnecting with an outdated token
Tailscale %C	Tailscale Stopped
!A已打通*9~B%o…	Tunnel established, probing latency...
^9 Pinky !6&k	Disable Pinky Cloud Relay
~f Pinky !6&k	Enable Pinky Cloud Relay
~K名*<Ollama）	Service Name (e.g. Ollama)
@H~S~N或^A~4	Web Quota engine download or SHA-256 verify failed
&O#,&>^L	Clipboard write unavailable in preview mode
&O下#,~5~k	Key copy unavailable in preview mode
~r~w~k^y到&>	Copied local API key to clipboard
^R#0~k^y到&>	Copied dedicated remote key to clipboard
#D1?j~N并~>~S	Step 1: Download & Start Engine
*,^K~Z*a	Run Remove Integration in desktop app
未完全满足句数或*b词限制	Missed sentence count or forbidden-word constraints
来访^C与@B~x?g	Refreshed connected clients and evaluation history
Thinking 推理=f	Thinking Signature
~p已^]@L&D%s维度	All standard verify dimensions covered
~m^K?C&[…	Running model verify probes...
仅 1#:?k，样本%q	Only 1 chunk receiv%2insufficient samples
ITL %l / &h%r	ITL Jitter / Max Stall
多站~B横向^i&f^y	Copied multi-endpoint speed comparison
~m^K&t&[…	Running SSE streaming speed test...
#1~:^6!5&f	Diagnostic summary export desktop only
&<~2~y并@u!9	Set to auto-check and prompt updates
%,^A^h*9=J	Update verified, restarting app...
~E人民币 / 美元!L	Toggle CNY / USD display
~E人民币 / 美元;e	Toggle CNY / USD pricing
=Z、~H%b与^6	Tunnels, Security Rules & Export
~0~d~C~d^6	Bridg&WTunnel%uExport
&r@x?s切贴~u）	Normal Window (click to Pin to Desktop)
*+与~g&L^o	Orb Skin & Usage Color Preview
@a~-（~l中@:）	Custom Proxy (Preserved from config)
每行?5，如 *.key	One pattern per line, e.g. *.key
^6!t AI ~g%8	Export Full AI Usage Billing
^B%Z直选，免手打!S	Pick via system dialog~dno manual typing
~s@4或^<&X	Toggle cloud bridge connection
%9直选 7 款球与#i	Pick 7 3D orb skins & sizes
&t（&Q SSE）	Streaming Speed Test (True SSE)
来访^C@M（零@I）	Connected MCP Clients (0 Tokens)
已^P^f&B@n!T）	Command modified (applies once)
~A*}~[^/	Click to open Usage Analytics
!K换^o*:#x	Hover to preview~dClick to apply
~A!]&z~[~}^/	Click below for full analytics
!P@a*+~4	Failed to clear custom orb skin
已~E?<AI %}	Switched AI workspace folder
@s*_或^r!f	Relay API Key or Access Token
已&C~z^E并~{重扫	Cleared scan cache and completed rescan
已@Q@N该%5告警	Muted quota alert for this provider
已@Q@N该!b~a!E	Muted timeout alert for this provider
!1「AI #k@N」	Enabled AI Task Completion Alerts
%C「AI #k@N」	Disabled AI Task Completion Alerts
切到深色^e（;s&c）	Switch to Dark Theme (Obsidian Optical)
切到浅色^e（白昼冷晶）	Switch to Light Theme (Daylight Crystal)
已~q并!P=3^H@u	Dismissed previous crash notice
4. ~e#N不~2&:	4. Prevent AC Sleep
Tailscale !W	Tailscale Mesh
~T Tailscale	Sign in to Tailscale
Muse !u=[	Bridge URL Ready
&O#,~5~k	Key copy unavailable in preview mode
#D3?j发一句话*c	Step 3: Send a 1-Line Test Prompt
Chatbox ~w教程	Chatbox Setup
^n^R*0^r@H	Allow Remote Access via Secure Tunnel
^z@-要!Y的落地!4	Select an exit node to delete first
~v可=7的@H~V	No Web Quota accounts available to query
~v该@O的~g@E@f	No usage trend data for this range
严格遵守句数与*b词约束	Strictly satisfied sentence count & forbidden-word rules
~r^V?h!j跳过）	Local runtime offline (skipped)
#U%f@W*d^H#A	Abnormally high prompt tokens on minimal probe
^H与扣分项（;,偏差）	Anomalies & Penalties (Deviations)
整包@_（无分块&U戳）	Buffered response (no chunk timestamps)
样本&R%q=G;r方差	Insufficient chunk intervals for variance
与%y*e差异越小越可信	Closer delta to official tokenizer = higher authenticity
!I存为&o以便&u&e	Save as baseline to track future drift
%]%,@N?+）	Notify on New Version (Default)
你主要想用~o做*f？	What will you primarily use Axon for?
~A!7!q待~q!a	Click to review pending approvals
^+&P@t (⌘K)	Command Palette (⌘K)
深空;s~d棱镜追光	Deep Obsidia=NPrism Rim
暖陶玄岩~d柔和护眼	Warm Basal;SEye Comfort
冷白瓷感~d白昼*7	Porcelain Ligh;SCrisp Daylight
*7磨砂~d适配壁纸	Translucent Blur~dWallpaper Adaptive
10?,@v或=_	10s instant link or named domain
~0^H掉线时?I	Auto-Reconnect When Tunnel Drops
!K调序或点 × ~Z	Hover to reorder or click × to remove
*]或点选=q~]	paste or select a URL first
^4/~j/~7~K	Cloud / Phone / Local Apps
~Q~9@3真伪与%h	Verify model authenticity & TPS
?C（4 层%s）	Model verify (4 Layers)
~t@p%G与预估;D	verify depth & estimated duration
被动握手@M（零@I）	Passive Handshake Profiling (0 Tokens)
^R@P^0审计与^7	Remote Session Audit & Rollback
会在你的~e上~+^f	Executes a shell command on your computer
会^P^B~H防护?6	Alters system security or Defender policies
涉及#<^F或~H?2	Touches sensitive folders or security boundaries
@-^V~<离线&a	Select a service to generate an offline QR code
New-API @s	New-API Relay
例外：=I^n?r	Exception: Folder Trusted
~p~i里![!U	Current URL has no access token
~n~T!f;:选填）	Web session token (optional)
#Y!b!_查不到%W	Balance check unavailable for this channel
%: URL(可选)	Console URL (optional)
① ~c=v%:~n	1. Open your provider web console
~m打包!Q!5信息…	Packaging redacted diagnostic bundle...
%4=z!o~+	Usage Analytics desktop only
1. @.~0~]^S	1. Persistent Public Tunnel URL
^S~i~d%Q~V	Static URL~dFree Account
%t~i~d&F~V	Temporary URL~dZero Signup
已在~7@Y~O^F	Extension folder detected locally
~m~> Pinky…	Launching Pinky...
Pinky 控~j~0	Pinky Mobile Bridge
~N~4？去官网%V下	Download failed? Get from official site
=.（选填 6 位）	6-digit pair code (optional)
^y 6 位^r#q	Copied 6-digit access PIN
%C?B^r&.	Closed mobile QR access gate
=-^y到&>	Copied local API key to clipboard
~O^F仅在!o~c	Extension folder desktop only
*,^K!x*c	Run test prompt in desktop app
@+?{旧%k并重~<	Hold to revoke old URL & regenerate
*,^K~s~w	Run 1-Click Connect in desktop app
*,~E^R^r	Toggle remote access in desktop app
!1@H^R^r	Enabled Web Quota remote access
%C@H^R^r	Disabled Web Quota remote access
^R^r&B~H隧道）	Remote Access (auth Tunnels Only)
~m~y@H~S…	Checking Web Quota engine...
已~{%v~d无^u	Scann%20 calls
=H*8或长度;,偏差	Character count or length deviated from rules
^y^Z@o@B&5	Copied remote capability evaluation report
@_ usage *8	Usage token counts returned
%H Tool Use	Native Tool Use
#t%x%f~4或!E	Some concurrent probes failed or timed out
@n未检出^H或扣分项	Zero anomalies or penalties detected
未^]?2（诚实声明）	Uncovered Boundaries (Honest Scope)
该!b=w@_~9清单	Endpoint did not return a model list
单块流!8（样本%q）	Single-chunk stream (insufficient samples)
¥ CNY（人民币）	¥ CNY (RMB)
&<%]%,@N	Set to notify when updates are available
先@L;R，稍;/选	Show everything for now
请~y^t或稍&g	Check network or retry
=<~d=o~I	Disconnec?/Click to resume
!1*:^9	O=NClick to turn off
~|!t AI ~g	Refresh local AI usage
~A~[#_@I^i	Click to view recent usage comparison
AI =0与~a~V	AI Monitor & Plan Accounts
~{@N附带轻@u音	Play Soft Chime on Task Completion
!t AI ~z~S	Local AI Usage Scanner
100%（%y原价）	100% (Official List Price)
~W^S~C!U	Paste fixed-route auth token
仅~7^O=D联网）	Localhost Only (Offline)
&r~8^P~2!C	Auto-Approve Routine File Edits
点=E^X加入或#o	Click to toggle in menu
简称*<哔哩哔哩）	Label (e.g. Docs)
^6 JSON ^/	Export JSON Details
370=r@U?q	370-Day Activity Heatmap
可微调^f后单次!C	You may edit the command before allowing once
!O*g~4~h@5	Failed to submit approval decisi*Vretry
~c@s~s&-	Open API Model verify Workbench
%9换^e或=]	Right-click for skins or bridge
@.&G（切勿;.）	Public QR (Keep Private)
AI ~D与~r~9	AI Apps & Local Models
^0![%T~h@5	Operation fail%2retry
梦境#B Prism	Prism Theme Studio
~r 256×256	Local 256×256
改用&+~C并~0	Switch to Quick Tunnel & Connect
+ @-%p~G…	+ Choose Another Folder...
^z?p=]」	click "Connect" first
已!z并~5!u	Connected & copied URL to clipboard
;f;_^L前~q」	Switched to "Ask Before Write"
已填推荐!S~h试测	Filled advised path%uclick Test
@K@H%i~4	Failed to load Web Quota module
@K~g分析%i~4	Failed to load Analytics module
用@X联系 Muse	WeChat%3Muse Bridge
Muse &X	Muse Cloud Connection
~5?7是否!z&P	Copy verify Prompt
已~c;H^F	Opened Web Bridge extension folder
~s~> Pinky	Launch Pinky
~s~2~N@,=p	Download Android Helper
插好;-~Q我的~j	Connec?/Detect Phone
看看还剩几个~L~V	Check available account pool
~m~2~c并出码…	Starting & generating QR...
^9同Wi-Fi^b	Stop LAN Gate
^d*<8000）	Port (e.g. 8000)
去~T Gemini	Open Gemini Login
@H^V遇到^H	Web Quota service encountered an error
~m~N并^A~S…	Downloading & verifying engine...
@|~>~7监听~i	Local listener not started yet
已@G并&C~T!f	Backed up and cleared slot login creds
相当于?| >10倍	>10× yesterday
~7!Z~R（@q）	Local env Status (Read-Only)
原@V&5^t已!C	Network allowed by source app
~5@n@o@B&f	Copy Evaluation Summary
未检出^H前置?_	No hidden prepended prompt detected
*/，&s#d	Legacy record, partial metrics
非^8!8无首块&U	N/A for non-streaming response
~o核实的客观事实	Verified Facts by Axon
~2~y并@u!9	Auto-Check & Prompt Upgrade
~+!R!j!Q）	Runtime Logs (Redacted)
%C~2~y^G	Automatic update checks disabled
，#R@f未受=d	; existing user data is untouched
=K%o!a头~l	Bearer Auth Header Config
缺少=v~G!S	Missing target folder path
@q~F下?3~f	Unavailable in Read-Only mode
@p / ~l!0	Detect / Setup!0
@U%[与#_%O	Activity Heatmap & Trend
#_@I与@O^i	Recent Usage & Period Comparison
循环~E下=q%M	Cycle to next view
全屏@V时~2躲避	Auto-Hide During Fullscreen Apps
精选^e（4 套）	Curated Themes (4 Presets)
Blur 高斯*7	Gaussian Blur
@s^M折算比例	Relay Spend Discount Factor
~7零~l^S~i	Zero-config private static URL
!-#j*W条	Enable Screen Edge Dock
=K与实验@o=x	Advanced & exp. Features
@a%9^+!p	Customize Right-Click Quick Menu
%d~e!e^+项	Add Local Apps, Folders or Links
离线~<@v&a	Generate offline QR code
^6 CSV 表格	Export CSV Table
!7~z并~|~a	Scan usage & refresh quotas now
~Q原理与^O;{	How verify & Speed Tests Work
?G与@B ↗	Remote Sessions & Eval ↗
%V?7#G@s	Test Any API Endpoint or Relay
!>@o;U与?2	Dynamic Capability Quiz & Scope
按^P后仅@n^n	Allow Edited Once
会强制!+!Y~8	Force-deletes files recursively
点&K红钮秒断~0	Click red button to cut connection
^4还没=]	Cloud bridge is not connected yet
?<AI %}	AI Workspace Folder
第三方~_ API	3rd-Party Relay API
22#9@U?q	22-Week Activity Heatmap
@+以~q^7此步	Hold to confirm step undo
#[^o与=t!0	3D Preview & Colors!0
已压缩并@V=Y	Compressed and applied background wallpaper
已!P@a=Y	Cleared custom wallpaper
=}（更换才填）	Saved (fill only to replace)
=_~C=}	Fixed-domain tunnel saved
^y~-@v%b	Copied proxy direct-routing rules
%C~7~a^l	Disabled local AI quota reading
已~{%5&}	Retested plan quotas
?f@2%i*i	Restored default module order
@K@j点%e~4	Failed to load checkpoints
至少填=q~a!S	Enter at least one quota JSON path
@s与@a^a	Relays & Custom Plans
~n%:;O填）	Web Console (Zero-Config)
![=y的^+&P	No matching commands
^6!Q=X~4	Failed to export diagnostic bundle
*}?Y板	Open Usage Analytics Dashboard
!r~S^1与!9	Engine Center & Updates
~s^6!Q=X	Export Redacted Diagnostic Bundle
~7#+%N~D	Local Gateways & Services
Pinky =>	Pinky Running
Pinky 已@S	Pinky Installed
~5*Y去=s	Copy Latest URL
~m建立外网~0…	Establishing tunnel connection...
我用的是别的^4	Using Another AI Client?
&+&8=p已装	Quick Tunnel Engine Installed
~m~E=6~F…	Switching to wireless ADB...
~m~2~N#w…	Downloading & installing...
我点好;-^g~Q	Allowed — Recheck
先在~7^[~c	Open in Local Browser
已*>@T^V	Reusing existing local relay service
@H~S已~>	Web Quota engine started
3&0&6接通@z	3-Step Quick Setup
@5~N / ~>	Retry Download / Start
^y所选~9=a	Copied model ID
可信^t与~V!Z	Trusted Network & Account Isolation
请填!T~i与^d	Enter a valid host and port
~A右上角!7~z	Click Scan Now at top right
^Z AI ^C	Remote AI Client
~p@y未^]此项	Not applicable to this protocol
@o降级或=f^H	Degraded capability or missing signature
长文^E与高轮%Y	Long-Context Cache & Multi-Round Sampling
^h项（%s&S）	Passed Checks (Consistent)
=z~u^C~+	Requires desktop runtime
?8&J TTFT	Time to First Token (TTFT)
~<%X / %r	Decode Speed / Stalls
单字&R TPOT	Time per Output Token (TPOT)
已从#m夹~Z	Removed from saved relays
~5!>=,~4	Quiz copy failed
已~E为简体&3	Switched to Simplified Chinese
~J?Z语言~4	Failed to save interface language
60?,?+）	60 sec (Default)
~5!Q!5&f	Copy Redacted Summary
~<!5&f~4	Failed to build diagnostic summary
~J^G?6~4	Failed to save update policy
~J^O#g~4	Failed to save usage mode
~J#g~F~4	Failed to save usage mode
^j%P%i~4	Failed to sync home modules
&X@c条	Cloud Bridge Controls
~A~E=Z	Click to switch tunnel route
?x!u	Copy connection URL
立刻^<!6~0	Disconnect cloud access now
在资源^Q器~c	Reveal in File Explorer
~s移到~u~J	Move to Desktop
@x形态与^N	Window Mode & Floating Orb
实验室 / =K	Labs / Advanced
@a^N^o	Custom Orb Preview
~g&L&p^o	Live Usage Color Preview
@a%I=Y	Custom Glass Wallpaper
^n^l~7~a	Allow Local Quota Scan
=_;:选）	Custom domain (optional)
^O=_~F	Use Named Domain Mode
&8~C!U	Backup tunnel token
~5~-@v%b	Copy Proxy Direct Rules
#j&K?+）	Right Edge (Default)
?x给^4	One-click copy for cloud AI
^6~g%8&5	Export usage billing report
~s=L~7!b	Audit All Local Endpoints
~9@B@P类型	Evaluation Task Mode
~W答卷!c%.	Paste Reply to Score%.
~W答卷!c*X	Hide Reply Box*X
=I^n?r	Trust This Folder
会^P^B@l表	Modifies system registry keys
会关机或=J~e	Shuts down or restarts the computer
点&K&z可~I	Click right button to resume
~m~<&a…	Generating QR code...
交给~7~D!q	Open with Local Tool
*+与#i	Orb Skin & Size
^l^V~R~4	Failed to read service status
@+~q?A	Hold to Rollback Session
@+~q^7此步	Hold to Undo Step
;x近30天~z	Fast 30-Day Scan
已!L~u^N	Desktop floating orb shown
~E@x~F~4	Failed to switch window mode
!u@|^>	Connection URL is not ready yet
改用=_~0	Switch to Fixed Domain & Connect
*j到该!C%b	Allow rule not found
&<「=|」	Set folder to Read-Only
&+~C=}	Quick tunnel settings saved
!1*W条	Edge Dock enabled
%C*W条	Edge Dock disabled
&C^E~I全量	Clear Cache & Full Scan
已&}该%5	Retested plan quota
^K#3^0~4	Repair action failed
;T&I~a@D	Waiting for initial quota fetch
~J%i布局~4	Failed to save module layout
按住;M拖拽*i	Drag up or down to reorder
%:~i不~H	Unsafe console URL blocked
=>~d@T	Running~dRelay
@K~S中心~4	Failed to load Engine Center
~c=+~4	Failed to open Connection Wizard
*}~4	Failed to open Usage Analytics
~E#k@N~4	Failed to toggle task alerts
~s~E亮暗^e	Toggle Light / Dark Theme
~f@H~4	Failed to enable Web Quota
!r~S^1中心	Built-in Engine Center
用^4^0~j	Control Phone via AI
=]（!W）	Connect (Persistent)
~p~C~0~4	Tunnel Connection Failed
~5~4~h@5	Copy fail%2retry
去~n开=_	Enable Domain in Console
去~n开@.?0	Enable Funnel in Console
~s@l~7通信	Register Native Host
#w;-^g~Q	Installed — Recheck
卡住了？~s~I	Stuck? 1-Click Recover
~O@S=x!0	Extension Guide!0
~q~Z*a	Confirm Removal
~v~9~g@f	No model usage data
~v~D~g@f	No app usage data
*j到=y的^J	No matching projects found
~7&q@Q~L	Local backend unavailable
未知(仅!-后)	Unknown (enable first)
MCP ~2=i	MCP Auto-Submit
知识截止&U披露	Knowledge Cutoff Disclosure
@_~9;<&S	Returned model ID matches request
=1器纯*k校准	Pure Tokenizer Delta Calibration
=v家族*e#f	Matches target tokenizer family
!B低于%H标准	Below official native behavior
行为%z明显偏移	Significant behavioral shift from baseline
~v^8%h%j	No streaming throughput curve
&t!E中断	Streaming speed test timed out
包含?8;T&U	Includes TTFT wait time
未观测到!T首块	No valid first chunk observed
~o~u灵动岛	Axon Desktop Dynamic Island
~o*W条	Axon Edge Dock
全局呼出^+键	Global Toggle Shortcut
^+键~U~4	Failed to set shortcut
=K%o!a头	Bearer Auth Header JSON
%g~G^0	More folder actions
%5与#X	Plan Quotas & Balances
?G与@B	Remote Sessions & Eval
AI ~D细拆	AI Tools Breakdown
@a~_~i	Custom Relay URL
~U与=K^Q	Settings & Advanced
%P%i与*i	Home Modules & Order
&4@x层级	Main Window Layer
^J!y;i…	Project safety rules & boundaries...
=}^J;i	Folder rules saved
~D与;z=f	Tool & Thinking Signatures
!s&-%.	Show Workbench%.
~5!>=,	Copy Dynamic Quiz
AI ^0=x	AI Stated Intent
~f?z	Enable Full-Auto Mode
~r^V红;>	Local Service Status
@[*+	Use as Orb Skin
?B连~K	Phone QR Connect
连^4·~j	Clou!2Phone
~s~>并出码	Start & Show QR
去=+搞定	Open Wizard
&a~<~4	Failed to generate QR code
~g总览与^M	Usage Overview & Spend
~[/^7!0	View / Undo!0
@-~G~4	Failed to select folder
;t~_=}	Custom relay settings saved
未%]需^]项	Nothing to import
!U已@{	Connection token reset
%5?g	Plan quotas refreshed
~v@a^a	No custom plans yet
~J后~O推送	Pushed by extension after saving
!Z=4与沙盒	Network & Account Sandbox
~9^A与~B	Model Verify & Speed
^R~0=<	Bridge Paused
@H需&|	Web Quota Issue
!Z=4需;C	Env Shield Alert
~E?z	Toggle Full-Auto Mode
~E&4%M	Switch Main Panel View
~m~c@S…	Opening installer...
弹&a~j扫	Show Phone QR
已@l~7通信	Native Host Registered
~m~Q~j…	Detecting Android devices...
~s出?B	Enable Phone QR
还![？去~N	Not installed? Download
不计入!H~g	Excluded from local totals above
~m;X?7…	Sending test prompt...
@H!1	Web Quota enabled
@H已@m	Web Quota disabled
~V与={	Accounts & Available Models
~s~w^C	1-Click Client Integration
;+~I旧@G	Restore Full Backup
?{并^g~<	Revoke & Regenerate
^m!A已@m	Dedicated channels stopped
纯净^[&|	Inspect in Clean Browser
^m!4已^G	Dedicated slot node updated
无~8^L%J	No file modifications
无可^7~y点	No rollback checkpoints
AI ~K^/	AI App Breakdown
@W!j^E）	Input (Cached)
@W（新^l）	Input (Uncached)
请*5@V!q	Handle in source app
~7&q未~+	Local service not running
?1与禁字约束	Format & Forbidden-Word Check
待;Y握手@p	Pending next handshake
~9#y&S性	Model ID Echo Match
~9#y不&S	Model ID echo mismatch
#u暗塞?_	Suspected injected system prompt
=1器*k%s	Tokenizer Delta Check
=d%Y~}度	Reduced sample completeness
#u%w或*l	Possible quantization / routing drift
同系列&d^i	Same-Family Baseline
~B#K^y	Copied speed test report
~B~x^y	Copied speed test log
~t&5^y	Copied verify report
~9与路由#y	Model & Route Echo
@k?_~y	Hidden Prompt Check
前后?n^i	Historical Drift Check
~o=+	Axon Connection Wizard
&D与^+键	General & Shortcuts
~K^G?6	Update Policy
^9~2~y	Disable Auto-Check
开机~2~+	Launch at Login
@2~.@O	Default Time Range
=0~|&R	Refresh Interval
~v~+!R	No runtime logs yet
!s%g?9	Show More Modules
?}%g?9	Hide Extra Modules
~E@x形态	Cycle window mode
%g~0=C	More copy formats
~}!u	Full Connection URL
=K~0=C	Advanced Formats
~2#{^L	Auto-Approve Writes
~E;e币种	Switch Currency
~c@E^i	Open Trend Comparison
^J~g细拆	Project Usage Breakdown
~9;o细拆	Model Ranking Breakdown
!s%M!p	Open view menu
~7;p@v	Stable Private Mesh
~U=F导航	Settings Categories
@{!U	Reset Token
⇧ ~Y;E	⇧ Always on Top
%9^+!p	Right-Click Quick Menu
@a强调色	Custom Accent Color
=_~C	Fixed-Domain Tunnel
~J^J;i	Save Folder Rules
*W位置	Edge Dock Position
精选实用~D	Built-in Quick Actions
看@E与^/	Charts & breakdowns
^j~r~x	Sync local AI logs
%4%M	Usage Analytics Views
@j@x#i	Restore Window
^9%4	Close Usage Analytics
%5全景	Plan Quota Panorama
~t@p%G	Verification Depth
&t轮数	Speed Test Rounds
^0!O~q	Security Approval Required
^n同类^f	Allow Similar Commands
^K受控^0	Execute Controlled Operation
*}	Open Usage Analytics
~g&L试看	Usage Color Tiers
@_^+动作	Back to Quick Actions
~v拖放~8	No dropped file
?B@v	Phone QR Connect
~2!q^U	Starting...
特斯拉离子球	Tesla Plasma Sphere
球内微缩星河	Miniature Galaxy Core
量子钛金虹彩	Quantum Titanium Iridescence
^a=B~a	Plan Quota Balances
&C~z^E	Clear Scan Cache
!v?1无效	Invalid image format
!v解码~4	Failed to decode image
%d^F~4	Failed to add folder
@w^l~a	Allow Quota Scan
@f^G^U	Updating...
?A~4	Session rollback failed
;Z@:原密	Leave blank to keep saved key
#e&v~k	Clear saved key
@H@T	Web Quota Relay
@P~{@N	Task Watchdog
去选!W~C	Pick Persistent Route
@[^n^L	Set Writable
测=E通不通	Test Reachability
腾讯%y!A	Official iLink Channel
重发^m钥匙	Rotate Gemini Key
看~j&a	Show Phone QR
^9~j^r	Disable Phone Access
*>@T	Reusing Local Relay
~[~w@z	Setup Guide
~f@H	Enable Web Quota
*Z~S	Recheck Engine
发一句话*c	Send Test Prompt
@H^V	Web Quota Service
@{=-	Rotate Local Key
改前~2@G	Auto-Backup Before Write
~Z*a	Remove Integration
?x~l	Copy Config Snippet
~v#s~D	No top app yet
~v~K归属	No app attribution
~v~9^/	No model breakdown
!_!g%o	Unable to verify right now
=H~.%s	Character Count Check
代码;[#f	Code Style Fingerprint
~:反向抽考	Supports Sampling
未开反向抽考	No Sampling
@[被测对象	Set as Target
按?k~.	Chunk-level timing
%K模板*d	Normal chat template overhead
*k^A^h	Delta verified
^-&d偏移	Baseline Drift Detected
行为%z&S	Logit behavior matches saved baseline
&v&d档案	Baseline archived
%H@o%s	Native Capability Audit
~r推理~S	Local Inference Runtime
卡顿与#z	Stutter & Smoothness
~5~B#K	Copy Speed Report
未@_*e数	No token count
!O*g~4	Approval failed
堆叠柱状图	Stacked Bars
链路=}	Proxy chain saved
%u%x^K@y/=1/~D/;z/%z%f…	%uRunning concurrent protocol, tokenizer, tool, thinking & logit probes...
;0把这步^v?t^P?a*n&V~p~8!e新^v&x^]	Restore this step to its pre-edit state? Newer edits in the file will be overwritten
;0把这?u?t^0?a*n&V~p~8!e新^v&x^]	Restore this change to its pre-action state? Newer edits in the file will be overwritten
@3~]*<https://api.example.com）	Endpoint URL (e.g. https://api.example.com)
@3~]	Endpoint URL
@3~i	Endpoint URL
~w教程	Setup Guide
@3!8较慢	Slow endpoint response
!i~O里~c^j并~q~n端?l	Enable sync in the extension and verify you are signed in
!i^[~c gemini.google.com ~T	Sign in at gemini.google.com in your browser
^z~T gemini.google.com	Sign in to gemini.google.com first
!B Tool Use、Thinking =f与^E	Tests native Tool Use, Thinking signatures, and Prompt Cache
*}（全年?q / 波动图 / %8^6）	Open Usage Analytics (370d Heatmap / K-Line / Billing Export)
~c^[~O^Q页~f「=c者~F」^Y@K「~o-;H」~G（轻量精简版%F可从开箱#E发布页;I~N~O包）	Enable Developer Mode on your browser extensions page%3Load unpacked Web Bridge extension folder (Lite users can download the extension pack from Releases)
%<住宅 IP	Static Residential IP
%<^[&O（~0~u内核后!L~7实扫@f）	Static browser preview (connect desktop core for live local scan)
%<^[&O	Static browser preview
~0~u内核后!L~7实扫@f	connect desktop core for live local scan
已;y	Hit
^y~}~i~h~W到 Muse#F~0*o	Copied full URL~dpaste it into Muse connection settings
#D1?j~c^[~O^Q页~f「=c者~F」^Y@K「~o-;H」~G（轻量精简版%F可从开箱#E发布页;I~N~O包）	Step 1: Enable Developer Mode on your browser extensions page%3Load unpacked Web Bridge extension folder (Lite users can download the extension pack from Releases)
#D1?j~N@,&8~0=p（约 6 MB）	Step 1: Download Android ADB Component (~6 MB)
^R开关已~c，但~p未@Y Tailscale 等~L非匿名!W~C	Remote access is on, but no auth persistent tunnel (e.g. Tailscale) is active
^Z=Z^H，!I~c=+或~E~C	Remote tunnel error~dopen Connection Wizard or switch tunnel route
点&K@6~t	Click right to verify
~A=h/#o，~:最多 6#:~9*3	Click to toggle (batch verify up to 6 models)
2. @_~c「=c者选项%3=A开关」	2. Enable Developer Options%3USB Debugging
2. Authentication：Bearer + !H~5=m#O	2. Auth: Bearer + Local Key copied above
请@W~K名和*p（1~65535）	Enter service name and port (1-65535)
请@W~K名和*p	Enter service name and port
该@O~v AI ~D@I~x	No AI tool usage in this period
该@O~v~9^u^/	No model call details in this period
跟随^B~-（无~-时%7^a=7）	System Proxy Only (Pause quota checks if absent)
跟随^B~-	System Proxy
无~-时%7^a=7	Pause quota checks if absent
含禁止=H或超出 4096 *q上限	Contains forbidden characters or exceeds 4096-byte limit
含!U~h勿;.	Contains auth toke=Ndo not share
含!U	Contains auth token
请勿;.	do not share
点上面&z可~2~>~K并~<&a	Click above to launch service and generate QR code
~A!]&z~5部署话术!3 Muse#.它的@u在~e或~j扫=E码	Copy the setup prompt below, send it to Muse, and scan the QR code it returns
!1;x?F30=r~z并~{^j	Enabled fast 30-day scan and synced
已*>@T^V（8084!<~T态由~7#R@T^Q，&F=n^j	Attached to existing local relay (:8084); session managed by existing relay
=u后&y!{出现可?x的!u	Once connected, your one-click copy URL will appear below
!U?g~h^g~5!u	Connection token refresh%2copy the new URL
*j到=y的~U项，换个关键词试试	No matching settings foun!2try another keyword
未@Y~L^t~-，@H~S!g!z Google ^V。^z~f~-&g	No working proxy detected to reach Google service%uenable proxy and retry
请@W!T*p（1~65535）	Enter a valid port (1-65535)
请@W!T*p	Enter a valid port
尝试*r;h关键词或~E~.@O	Try adjusting your search query or switching time period
仅限#Z的^m^c~C~j&G	Private mesh only (your auth devices)
仅#Z%BTailscale ~j&G	Private Tailscale mesh only (your auth devices)
请~y^t?o后^g~N~S	Check network or proxy settings and re-download the engine
!i~u^C内~f@H~S	Start Web Quota engine inside the desktop app
已?.并拆分?E与~k	Auto-parsed endpoint URL and API key from pasted text
&v~k	Saved key
dsh-agy-link 插件	dsh-agy-link Extension
Tailscale ^C已!d。=5^4@z可~[~p~C	Tailscale client is online. Open Cloud AI wizard to view active route
Tailscale ^c~C	Tailscale Encrypted Mesh
Tailscale ;p~C	Tailscale Persistent Route
~W~] https://…	Paste URL https://...
~W API ~k sk-…	Paste API key sk-...
@|扫到;4^O~x	No Local AI Usage Records Found Yet
@|收到^[%BGoogle ~T~R~h在~O里~c^j并~q~n端?l	No Google session synced ye;Senable sync in extension and sign in
frpc.toml;:选）	frpc.toml path (optional)
?6^H*4*5@V!q）	Policy error (check in source app)
?6^H	Policy error
tok/s（1s 滑窗）	tok/s (1s window)
1s 滑窗%j	1s Window Curve
1秒滑动@x&p~<%h%j	1-second sliding-window live decode throughput curve
@-?<AI %}	Choose folder for AI
@-%p~G	Choose another folder
录屏 / 会议防窥隐身	Hide from Screen Recording / Meetings
已@V@a!v	Custom image applied
已更换@a^N!v	Custom orb image updated
一~V一^S IP~d不改~e&U（^m;w锁=v时区，^[锁^m~-与语言）	1 account = 1 static IP~dnever alters system clock (isolated timezone, proxy & locale)
~s转=6（拔线不断）	Switch to Wireless ADB
~f后只在%+~e上^l~l查%W#P;N传或~J#Q~V^b	Reads local configs on your device only; never uploads or stores passwords
~f 5 @C=.	Generate 5-Min PIN
$ USD（美元）	$ USD (US Dollar)
;f;_~2#{^L」	Switched to "Auto-Approve Writes"
&<「^n^L」	Set folder to Writable
~N&+&8=p	Download Quick Tunnel Engine
~N@,&8~0=p	Download Android ADB Helper
~m^l中&[	Reading status, wait...
~m^K?C&[	Running model verify, please wait...
~m^K&t&[	Running SSE speed test, please wait...
~m?H~g&[	Scanning local AI usage, please wait...
*]?E	Paste an endpoint URL first
^z;K?E	Paste an endpoint URL first
^z填写?E	Enter an endpoint URL first
~o~2加锁转!3!6 AI；「^<;W~p=/「=|」时!{=j~j^L	Forwarded encrypted to Cloud AI; mobile writes are blocked when disconnected or Read-Only
~o=M@f%m	Import Legacy Axon Data
*]订阅%k	Paste a sub URL first
*]订阅%k?o!4%k	Paste a subscription URL or proxy node link first
请~c^C~y~0	Open client app to check connection
?.~9	Auto-detect model
~2=7={	Auto-fetch available models
按~9@o~2^j;M文与识图，&I!i^C~W=-^c~J	Syncs context & vision by model capability, paste local key in client on first setup for encrypted save
@Y=M短 ID 重叠，!I在 AGY Lab ^g~J~9并~W=-	Legacy short-ID collision detected, re-save models in AGY Lab and paste local key
!i AGY Lab ~9~0中~W=-以^B^c~J	Paste local key in AGY Lab Model Connections for OS-encrypted storage
5 @C=.	5-Min Pairing Code
5 @C%t=.	5-Minute Temporary Pairing PIN
~m~Q=Z	Checking connection routes
~m^O此~C	Active Route
?Y板=L!0	Health Check!0
?Y板=L	Health Check
!4与低&J链	Nodes & Low-Latency Chains
!4已*-	Node saved encrypted
该~K下~v~9~x	No model records under this app
该日无%v~x	No record on this day
=Y#5度	Wallpaper Opacity
@a~-	Custom Proxy
~2@p~-	Auto-Detect Proxy
呼出~o主窗	Show Axon main window
~a~|~4	Quota refresh failed
你想做*f？	What would you like to connect?
你想做*f	What would you like to connect?
^c~k	Encryption Key
*-~k	Save Key Encrypted
@Z尚无~x~d点%4可#/~z	No usage toda?yOpen Analytics to scan
^l^Z^C@B~x~4	Client eval load failed
^l^C@B~x~4	Client eval load failed
~m?H~x…	Scanning local AI logs...
?b&4或%4~l	Configure in Main Panel or Analytics
^l?G^0~x~4	Session load failed
^l!D^0~x~4	Session load failed
SSE ^8;}~B	Run SSE streaming speed test
~0@]已被占用	Tunnel domain is already in use
^F内仍有&q@P在~+	Active jobs are still running in this folder
初始化%4~4	Analytics init failed
@D={%e	Fetch latest model list
~v%5~x	No plan quotas configured
!P=3^H~x~4	Clear crash failed
^l~S~R~4	Engine check failed
~m=]…	Starting tunnel...
=Z^H	Tunnel Error
=Z遇到^H	Tunnel Error
~G不;,	Folder does not exist
%H@o!B^A	Native Capability Audit
~r后端不~L	Local backend unavailable
~8~H%b (.axon/ignore & rules.md)	Folder Security Rules (.axon/ignore & rules.md)
#m的@s（^B@/库^c存储）	Saved Relays (Encrypted in OS cred Vault)
%u%x^K@y/=1/~D/;z/%z%f...	%uRunning concurrent protocol, tokenizer, tool, thinking & logit probes...
免额外买 API Key，把^[里?l%BGemini @H转成~r OpenAI ;d@3#>接进 Antigravity、Cherry Studio?D Chatbox	Convert your signed-in Gemini browser quota into a local OpenAI-compat API for Antigravity, Cherry Studio, or Chatbox
由开源^J Pinky 负责&Q~j画面与触控=D把 20MB ;m塞进~o@S包!<~o~2加锁转!3!6 AI；「^<;W~p=/「=|」时!{=j~j^L	Powered by open-source Pinky for live screen & touch
~9指纹%f（%4%3?C）、@H~r@R（主%M%3@H）及;t~_~C（~0与^6%3frpc / bore）均@2^>，;v^O^X	Model Fingerprint Probe (Analytics%3Model Verify), Local Web Quota Gateway (View%3Web Quota), and Self-Hosted Relays (Bridge & Export%3frpc / bore) are all ready whenever needed
=w%] Claude Code、Codex、Antigravity、Cursor、Ollama?D~o~0的*/。~A!]&z!7#/!t~z	No history found yet for Claude Code, Codex, Antigravity, Cursor, Ollama, or Axon Bridge. Click below to scan your machine
%n前!I在^B「Windows ^G」里%7~2^G 7=r；另外删^B^F、写#<#L、窗体截屏与~j#<^0仍需~7~q，%n期间!g^R绕过	Pause Windows Update for 7 days before leaving. System deletes, sensitive scripts, window captures & sensitive phone actions always require local approval
免装 Python、不打入主包：~:在 Gemini ~n版右上角浮出%H灵动岛与页内!O卡片，也~: Gemini %y!o@6^u~7~G	Zero Python dependency: adds Dynamic Island & inline approval cards to Gemini web, plus local folder access
为 Gemini ;I&j?5可!J@m的私密&.#P不会^v或轮换你原本连着 Muse / Cursor / Cherry#F旧!U	Issues a revocable Gemini-only token without disturbing your main Muse / Cursor / Cherry token
@2^9。~f#T^h Tailscale 等非匿名!W~C把!S挂在现有~H^d下；匿名 Cloudflare %t!A!{%S^r	Off by default. Exposes over auth persistent tunnels (e.g. Tailscale)
~:两种@B=C：?p~5!>=,」;X给^Z AI，由其^u MCP ~2=i=k将=b~}!G~W回!]进行@o;U与?n&e	Two ways to evaluate: copy the dynamic quiz for automatic MCP submission, or paste the AI reply below for capability & drift scoring
该~l缺少*a清单元@f，!g做~H差量~Z。;J「;+~I旧@G」将@6^]~w后新增或^P的@L~9，@2已*b~2^]	Missing delta manifest; full backup restore will overwrite any models added since integration
=w@Y;A^C~w；当^Z AI ~D^h MCP ~0~o=g此处!{@M^C;<、@y^1与%x习惯	No external MCP clients detected yet. Once a remote AI connects, its client ID, protocol version & concurrency profile appear here
;A^C经 MCP ~w=g~2~x^C=a、^1、@y^1、传输=C、%x突发路数与轮询&R@F@I~a	auto records client name, version, MCP protocol, transport, burst concurrency & polling cadence at zero token cost
走「@X%3Muse%3~o%3家里~e」单链路，只用腾讯%y iLink !A@F另建第二个@X机器人	Single chain: WeChat%3Muse%3Axon%3PC via official Tencent iLink channel
@u：~f@.~0并~J Pinky ~k=g#J!{~<受~o~H#q!/%BPinky*z?]	Tip: Start a public tunnel and save your Pinky token to generate a protected Pinky MCP URL
每次随机~<无答案的*8与禁字约束题，@B@o梯队与前后%w*l。单轮纯文本问答!g证明?c?4型号	Generates randomized counting & constraint prompts to detect capability tier and regression drift. Single-turn text cannot prove exact model weights
1. ~c Cherry Studio%3~U%3~9^V%3@-「OpenAI」;d=8商	1. Cherry Studio%3Settings%3Model Provider%3OpenAI compat
~p~m*>已有@T^V（8084!<~V~T态由~7#R@T&n，!]={可@6^u	Reusing external local relay (:8084)
~p是&+%t~]，换线或=J后会变~i；%n前请切为 Tailscale !W或=_	Using a temporary Quick Tunnel URL that changes on restart
1. ~c Chatbox%3~U%3~9=8方%3@-「OpenAI API ;d」	1. Chatbox%3Settings%3Model Provider%3OpenAI API compat
?2=x：单轮纯文本问答!g;L证明?c?4型号，本#K仅用于@o梯队;U与历次%w*l^i	Scope note: single-turn text Q&A cannot prove exact model weights
~p~f了「?i前先问我&H%n后~e%Z没人点会一直干等；!I~f「=I^n?r」	"Ask Before Write" is active
把^[里?l%BGemini 免费/会员~a转成~r@3#>填进 IDE?D聊天~K	Expose signed-in browser Gemini quota as a local OpenAI-compat API for IDEs & chat apps
#w~O=g~c gemini.google.com ~T并~f~O内=m@H^j」	Install extension, sign in to gemini.google.com, and toggle on Web Quota Sync
?H^C=g将按~G聚合每个^J的~g、^M与所^O~K / ~9^/	Scan local AI clients to aggregate tokens, cost, apps, and models per project folder
主推配合 Muse ^4^O：选?5=Z，把~<的!u粘进 Muse 就行	advised with Muse / Cloud AI: pick a tunnel route below and paste the generated URL
选「&6 (5~15s^p/「%G (15~35s^p，!F~s~t」看三栏&5	Choose Quick (5-15s) or Deep (15-35s) and click Verify for a 3-column audit
~p在%t^F或磁盘映像中~+。请把~K移到~u，Mac 也可移到「@V;m」	Running from a temporary folder or disk image. move Axon to Desktop
&M~[&YHTTP #+@a^d~R（含梦境换肤 Prism），~:~s&N或转!3~j~H^r	Monitor local HTTP gateways, custom ports & Prism with 1-click start/stop and secure mobile access
3. API ~k点!H「~5#O后~W；~9;|!H#G={名^X	3. Paste Local Key copied above and enter any available model ID
~S已~>，但还![^j到?l%BGoogle ~V。请~{@z#D2&0	Engine running, waiting for Google account sync~dcomplete Step 2
~e已经插上~j;-但~j弹出=m^n=A」还没~q。点完^n再点&y~y	Phone detected over USB, awaiting "Allow USB Debugging" confirmation on phone screen
~p=/@[「=|&H^R^h@X让 Muse ^P~8&x~2=j	Workspace is Read-Onl?yremote file edits from WeChat/Muse will be blocked
&I^O~2~N%y@R（SHA-256 ^A）@F额外占~u@S包#4	Downloads SHA-256 verified gateway on first use without bloating the installer
先在上面选?5~C!F=]&H!z后#J!{出现可~5的&w~l	Start a tunnel route above first
@Y?3见@c或双向?1=H^x以高亮标记!L~h仔细核对;/决定	Invisible control or bidirectional Unicode characters detected and highlighted
不挂个人@X号、无封号#n，Muse 会申请=q;L的%y@X机器人	Uses an independent official WeChat bot
@<%T后 10 @C内，在@X里给新机器人发第?5消息^X~{*u	Send your first message to the new bot in WeChat within 10 minutes after scanning to finish binding
突出=Z、~G?0、~H!O与?G，分析图表收入%g?9	Highlight bridge tunnels, folder permissions, security approvals, and remote sessions
~j已经^>，只要^4!z了这台~e，它就能@6^0这台@,~j	Android device read?yconnected Cloud AI can control it within your safety policy
~r~-^d?3达或 Google !a!E?e~y~-~K~R	Local proxy unreachable or Google timed out
~};R@L 5#:%P%i，兼顾 AI ~a~.与~r~H~0	Show all 5 home modules for both AI quota tracking and local security bridge
@|~f@.!W~C，%n后@X!e Muse !g连回家里~e	No persistent tunnel active
已^n AI ?i并=I信任~p~G#M?m受~7!/）	Folder is writable and trusted
~o@S包小巧轻便，%Q*f~D时再;v~N@F往~e塞多余~K	Axon stays ultra-lightweight
;X?7&P%o链路与~T态，~q可%K拿到 Gemini !G	Send a quick ping to verify end-to-end session & Gemini response
聚焦^a#X、@Z^M、AI ~D^/与%O?q，%P更清爽	Focus on plan quotas, daily spend, AI tool breakdown, and activity heatmap
行为%Y与@y%s!g@6证明?4?c型号=G^]项将;I列出	Behavioral sampling & protocol checks cannot prove exact underlying weights
^h Pinky ~0 iPhone?D@,~j，@,也可@v	Control iPhone or Android via Pinky, or use lightweight Android ADB
~p是^[^o。*,~c=+，~y~7和~j~R	Browser preview mod&Wopen Connection Wizard in desktop app
~r#+@T^V=[，严格仅监听&Y127.0.0.1	Local gateway & relay ready, strictly bound to 127.0.0.1
~v?G^0~x。^Z AI ~w~o#S按@P=F审计	No remote session logs yet. Connected AI actions will be audited by task here
~v~7~9~x~h在!H&-;|@s~i与~k@4?7	No local model history yet
「~c~K~2~I~0」未~f，~e意外=J后不!{上线	"Auto-Resume on Launch" is off
;A@q~0~F：已*b@L单~V与!+&N@c，仅可~[	External read-only mode: per-account and batch controls are disabled
~v%5@f~h~A右上角~|或在&4*o~l@/	No plan quota data ye;Sclick Refresh above or configure creds in Settings
只*r%P@2;R@F会^9#Q?9#|?b*o~E	Only adjusts default home layout. All features stay active and can be switched anytime in Settings
!1「~0期间防止^B休眠」~h;l保持=l插好不合盖	Keep-awake while connected is enabled
~p~K正处于「^<」~R，所有^R^P与^K均&x=j	Bridge is currently disconnec?/all remote actions are blocked
@-左侧!D以~[每步^0&b、代码%J^i与~y点^7	Select a session on the left to inspect step details, diffs, and rollback checkpoints
!F;}~B」（1 轮或 3 轮!<~2汇总多站^i榜	Run Speed Test (1 or 3 rounds) to build a multi-relay comparison table
!I在^B=l*o将接通=l后的~2&:改;_从不」	Set AC power sleep timeout to "Never" in system power settings
让 Muse ^r你选定%}#.@w~[或^P~8	Grant Muse or Cloud AI controlled access to your selected folder
你已#e%N~D%e#|?b!]%+%d~e!e~K	Service list is empt?yadd any local app or port below
^h@X iLink ~w，%n前~y~0和!O~R	Connect via official WeChat iLink and run the away-from-desk readiness checklist
请稍等几秒，=u后&y!{出现可?x的!u	Wait a few second%uyour one-click copy URL will appear below
选~7!b/!X站=k在&-;K URL 与~k	Pick a discovered endpoint / saved relay, or paste URL & API key
Tailscale @|^>~h~c^C~y~0	Tailscale is not read?yopen the Tailscale app to check login
3. ~k~W!H~5=m=-&H^X@6!x	3. Paste the Local Key copied above to start chatting
!1~c即连与掉线?I，^t波动!{接回	Auto-connect on launch and auto-reconnect on drop are both enabled
&M^Q~7%N网关、梦境换肤 Prism 与@a^d&N及~j^r	Manage local gateways, Prism, custom ports, and secure phone QR access in one place
*2?I未~f，家里宽带闪断后不!{@g	Auto-reconnect is off~dbrief network drops will not recover auto
@R进程#r^H退出*9按退避&R!/性#8	Gateway exited repeatedly and is cooling down with backoff
&I~t^h后~2留档，;Y&u~2^i?n	Auto-saved on first pass for future drift & downgrade detection
扣除 TTFT#F纯~<%X与@e、TPOT	Pure decode throughput excluding TTFT, peak TPS & TPOT
!_读不到~0~R~h~q~o~m~+&g	Unable to read hub statu%uverify Axon is running and retry
扣除模板*d，&e纯 Token *k#f	Subtracts template overhead to verify pure token deltas
~5=,!3^Z AI，~2^u~D=i	Copy prompt to remote AI; it submits answers auto via MCP
!3~n或^Z AI，粘回~}!G^X!c	Send to any web/remote AI and paste its full reply back to score
#U "Hi" %f核对@W*d与!8头	Minimal "Hi" probe audits input token overhead & headers
?8&J及多轮 P50 / P95 %z	Time to First Token with multi-round P50 / P95 latency
已^O^S!W~i，=J或@g不会掉~i	Using a persistent URL that survives restarts and reconnects
为~n#E!o~U!u和;H	Set up private Gemini endpoint and browser Web Bridge extension
&F^g~T。请~f~0开关，再~|~R	Already signed i=Nturn on Tailscale connection and refresh
^L原版~l~8#|可~H~Z*a	Writes cleanly to config with 1-click reversible rollback
*/，&s#d=D参与~p;o榜）	Historical record with partial metrics
块&R%l、&h%r与 1s 滑窗%j	Inter-chunk jitter, max stall & 1s sliding-window curve
@-要~0的*0或@V#.;{~{~U	Choose a device or ecosystem below for guided step-by-step setup
%F新增~9与@a字段将原样@:	User-added models and custom fields will remain untouched
低熵%z与&d计算 JSD 差异	Compares low-entropy token distributions against baseline via JSD
适合%t~0。@g后~i可能变化	Great for quick sessions; URL may change after reconnect
%d!4#T绑^S IP 与沙盒	Add proxy nodes to bind static egress IPs & isolated browser sandboxes
!6~0未被^<，@w~R%K	Cloud bridge is active and authorization is healthy
适合经常从%p*0~0这台~e	Best for reliable, everyday remote access across devices
!O*6，~p!a已被%S	Approval denied; request was rejected
，原!T!f已@:	; original valid creds preserved
!B#p与防;.；@,=|@F改~U	Verifies egress & leak protection; Android is read-only and never alters settings
^-旧~x，仅含#t&s	Historical record with partial metrics

~P选\\s*=U$	$1 selected
^(\\d+)\\s*\\/\\s*(\\d+)\\s*!L$	$1/$2 shown
^(\\d+)\\s*\\/\\s*(\\d+)\\s*^>$	$1/$2 ready
^(\\d+)\\s*\\/\\s*(\\d+)\\s*~{$	$1/$2 done
^共\\s*(\\d+)\\s*条$	$1 total
^?L$	Last $1 Days
^前\\?K$	Prior $1 Days
^&1s*(\\d+)\\s*周$	Last $1 Weeks
^?L%O$	$1-Day Trend
^?L@I$	$1-Day Tokens
^?L^M$	$1-Day Cost
^?L&m$	$1-Day Total
^?L零~g&U轴$	$1-Day Zero-Usage Timeline
~P~{%v@9?L~v^u$	Scann%20 calls in last $1 days
^?L@E图;Q左右方向键、Home 和 End ~[%U^/$	$1-day trend chart; use Left/Right, Home & End keys for daily details
^?L#2@e?N\\s*(.+)$	$1D daily peak: $2
^&1s*(\\d+)\\s*周&2;8@U$	Last $1 Week?O2 active days
^%]%,\\s+(v?[\\w.-]+)，!I^G以获得更稳~0体验$	New version $1 availabl&Wupdate advised for better stability
^%]%,\\s+([^^{+)!M	New version $1: $2
^%]%,\\s+(.+)$	New version $1 available
^~m~N%,\\s*([^@r]*?)(?:[@r](\\d+%)[）)])?*L?$	__FN__0
^%,\\s*(.*?)\\s*=[*9=J@V*L?$	__FN__1
^%,~>*6自检^x?t~L^1(.*)$	New version failed startup self-check; rolled back to working version$1
^(.+?%{~p^1未^v~X	$1 (current version unchanged)
^~p已是@J版\\s*(.*)$	Already up to date ($1)
^约\\s*(\\d+)\\s*@C$	~$1 min
^约\\s*([\\d.]+)\\s*m\\s*=e$	~$1m to limit
^约\\s*([\\d.]+)\\s*h\\s*=e$	~$1h to limit
^预计\\s*([\\d.]+)\\s*@C=e$	Est. $1 min to limit
^预计\\s*([\\d.]+)\\s*h\\s*后=e$	Est. $1h to limit
~P~+\\s*(.+)$	Uptime $1
^(?:=B|余)\\s*([\\d.]+%)$	$1 left
^(?:周余|周=B)\\s*([\\d.]+%)$	Weekly $1 left
~P用\\s*([\\d.]+%)$	$1 used
^~o\\s*v([\\w.-]+%{绿色便携~X	Axon v$1 (Portable)
^~o\\s*v([\\w.-]+)$	Axon v$1
^(\\d{2,4})年(\\d{1,2})月(\\d{1,2})日$	$1-$2-$3
^(\\d{2,4})年(\\d{1,2})月$	$1-$2
^(\\d{1,2})月$	__FN__2
^(\\d+)\\s*周$	$1w
^?d$	$1d
^(.+?)\\s*起当周$	Week of $1
^(\\d+)d\\s+(\\d+)h\\s*后@{$	Resets in $1d $2h
^(\\d+)h\\s+(\\d+)m\\s*后@{$	Resets in $1h $2m
^(\\d+)m\\s*后@{$	Resets in $1m
^(\\d+)\\s*秒前$	$1s ago
^(\\d+)\\s*@C前$	$1m ago
^(\\d+)\\s*小时前$	$1h ago
^(\\d+)分(\\d+)秒$	$1m $2s
^(\\d+)分$	$1m
^(\\d+)秒$	$1s
^([\\d.,]+\\s*[KMB]?)\\s*\\/\\s*分$	$1/m
^([\\d.,]+\\s*[KMB]?)\\s*字\\/分$	$1 tok/m
^([\\d.,]+\\s*[KMB]?)\\s*字(?:数单位|数)?(.*)$	$1 tok$2
^;q\\s*([\\d.]+)$	FX $1
^&p;q\\s*1\\$=([\\d.]+)¥$	Live FX $1 CNY/USD
^燃烧\\s*([\\d.]+)\\s*%\\/h$	Burn $1%/h
^^E\\s*([\\d.]+%)$	Cache $1
^相似\\s*([\\d.]+%)$	Similarity $1
^*e\\s*Δ([+-]?[\\d.]+)$	Tok Δ$1
^熵\\s*([\\d.]+)$	Entropy $1
^@e\\s*(.+?)!j扣\\s*TTFT*w?P	Peak $1 (excl. TTFT, $2)
^@e\\s+(.+)$	Peak $1
^&l\\s+(.+)$	Daily avg $1
^月底预估\\s+(.+)$	Month-end est. $1
^上@O\\s+(.+)$	Prior period $1
^(.+?)\\s*\\/\\s*观测日$	$1 / active day
^(.+?%{低→高~X	$1 (Low%3High)
^待~q\\s*(\\d+)$	$1 Pending
^%6~D(?:&2\\d+)\\s*~9)?$	__FN__3
^(\\d+)\\s*款~D$	$1 apps
^(\\d+)\\s*款~K$	$1 apps
^%6^J$	$1 projects
^([\\d,]?T!x$	$1 sessions
^%6$	$1
^(.+?)\\s*&m$	$1 Total
^(\\d+)\\s*~9$	$1 models
^%6~9$	$1 models
^(\\d+)\\s*!x$	$1 sessions
^(\\d+)\\s*^u$	$1 calls
^(\\d?T^u$	$1 calls
^(\\d+)\\s*组$	$1 groups
^(\\d+)\\s*组可回看$	$1 sessions
^(\\d+)\\s*处可@j$	$1 restorable
^(\\d+)\\s*条可@j$	$1 restorable
^=U待~q$	$1 pending
^=U可!9$	$1 updates
^=U需;C$	$1 warnings
^=U!d(?:@9~R良好)?$	$1 online
^=U@o(?:@9~R良好)?$	$1 tools
^=U需!q@9~A&|$	$1 issue%uClick to inspect
^~D箱&2\\d+)\\s*大%N@o$	Toolbox~d$1 Core Capabilities
^(\\d+)\\s*步$	$1 steps
^(\\d+)\\s*分$	$1 pts
^(\\d+)\\s*站$	$1 endpoints
^%6@U日$	$1 active days
^?d上榜$	$1d in top
^%6*|$	$1 live configs
^%6?k$	$1 chunks
^(\\d+)\\s*家已~w(?:@9按最快用完*i)?$	$1 connected
~P~w\\s*(\\d+)\\s*\\/\\s*(\\d+)\\s*家$	$1 / $2 connected
^~G\\s*#([\\w-]+)$	Folder #$1
^~V\\s*#([\\w-]+)$	Account #$1
^;L沙盒序号\\s*#([\\w-]+)$	Sandbox Slot #$1
^?G与@B&2\\d+)\\s*组$	Remote Sessions & Eval~d$1 groups
^?G\\s*(.+)$	Remote Session $1
^^7\\s*(\\d+)m(?:\\s*\\((\\d+)\\))?$	__FN__4
^?A\\s*\\((\\d+)\\)$	Rollback All ($1)
^@+?A\\s*\\(%6~y点\\)$	Hold to Rollback ($1 checkpoints)
^@K%g;{!j!L\\s*(\\d+)\\s*\\/\\s*(\\d+)\\s*步~X	Load More ($1 / $2 steps shown)
^!s%g?9!j收纳\\s*=U~X	Show More ($1 hidden)
^^];b\\s*AI\\s*~D$	Across $1 AI apps
^~7\\s+(.+?)\\s+~-~R=0与~s~>&B~7\\s*(\\d?v	Local $1 proxy monitor & 1-click launch (localhost:$2 only)
^&M~[\\s+(.+?)\\s+等~7^d红;>，~:~s&N或转!3~j^r%A	Monitor local ports ($1, etc.) with 1-click start/stop and mobile QR access.
^&M看\\s+(.+?)\\s+&N与~j^r%A	Manage $1 start/stop and mobile QR access.
^&M^Q\\s+(.+?)\\s+^V与~R$	Manage $1 services & status
^;h?\\s+([\\w\\u4e00-\\u9fff\\s/·]{2,30})*L$	Search $1...
^(.+?)\\s+等\\s*=U!d$	$1 + $2 online
^(.+?)\\s+(?:~-@R|@R)$	$1 Gateway
^(.+?)\\s+~D$	$1 Tool
^(.+?)\\s+!d$	$1 Online
^^f包含禁止的?3见或@c=H\\s*(U\\+[0-9A-F]+)@r\\w+)!<*g#S被@6%S$	Command contains forbidden invisible/control char $1 ($2) and will be rejected
^^f超出\\s*(\\d+)\\s**q上限（~p\\s*(\\d+)\\s**q!<*g#S被@6%S$	Command exceeds $1-byte limit (currently $2 bytes) and will be rejected
^^n同类(?:~H)?^f?U	Allow Similar ($1)
^等;b（共;b~X	+$1 more ($2 total)
^@Z?-超\\s*(.+)$	Daily spend > $1
^#5度\\s*(\\d+%)$	Opacity $1
^;D\\s**P~A~[$	Took ?XClick to view
^(.+?)\\s*@P~{$	$1 task completed
^~A~E为!n$	Click to apply "$1"
^=t;c\\s+([<>\\d%-]+?V!K换球$	Tier: $1 ($2*{Hover to preview
^(.+?)\\s*还没~f~j^r$	$1 mobile access is not enabled yet
^(.+?%{!K#[^o~X	$1 (hover to preview)
^@Z@9日预算\\s*(\\d+%)$	Toda?y$1 of budget
^@Z@9近7&l\\s*(\\d+%)$	Toda?y$1 of 7D avg
^试看~g达到\\s*(.+?)\\s*时的^N&L$	Preview orb color at $1 usage
^^o@Z~g达到\\s*(.+?)\\s*时的^N&L效果$	Preview orb color when daily usage reaches $1
^^4已~0&2\\d+)ms$	Cloud Onlin&W$1ms
^~m@g\\s*\\(第\\s*(\\d?T\\)$	Reconnecting (#$1)
^~0中断*9?I（第\\s*(\\d?T~X	Connection dropp%2auto-reconnecting (#$1)
^@U~D;b&2\\d?T^u$	$1 active app?O2 calls
^!t\\s*AI\\s*([\\d,]?T^u@9^E;y\\s*([\\d.]+%)$	$1 AI call?O2 cache hit
^(.+?)&2[\\d,]?T^u@9^E;y\\s*([\\d.]+%)(?:@9~o\\s*([\\d,]?T)?$	__FN__5
^([\\d,]?T^u@9^E;y\\s*([\\d.]+%)(.*)$	$1 call?O2 cache hit$3
^~o(?:&m)?帮你省(?:下|了)\\s*(.+?)\\s*(?:Tokens|字数)(?:@r[\\d,]?T=n^l省流）)?$	__FN__6
^370;2@9@U\\?K@9合计\\s**P最长#r\\?K@9#}!K~f聚光灯$	370!2$1 active day%uTotal $2~dBest streak $3!2Hover for spotlight
^全量&l\\s**P~A=5@E^i$	Overall daily avg ?XClick for trend comparison
^(.+?);c\\s*\\((.+?)\\?V~A~[详细^i$	$1: $2 ($3*{Click for comparison
^*P已~{%v，本@O~v^u@9可~E@O~[$	?XScanned, 0 calls in this perio!2Try another range
^=>~9!M	Loaded models: $1
^(.+?)\\s*未~+$	$1 offline
^共\\s*(\\d+)\\s*款~D占比@9!K~[$	$1 apps shar&WHover to inspect
^;F?N\\s*(.+)$	Source: $1
^;F\\s+(.+)$	Source: $1
^@W\\s**P!w\\s**P^E\\s*(.+)$	In ?XOut $2~dCache $3
^(.+?)\\s*@W\\s**P^E\\s**P!w\\s*(.+)$	$1 In $2~dCache $3~dOut $4
^%J\\s*(\\d+?V可^7\\s*(\\d+)$	$1 edit?O2 undoable
^(\\d+)\\s*步\\s*\\((\\d+)\\s*~4\\)$	$1 steps ($2 failed)
^(\\d+)\\s*步@r\\d+)\\s*?u~X	$1 steps ($2 edits)
^(\\d+)\\s*?u$	$1 edits
^(\\d+)\\s*~4$	$1 failed
^最&1s*(\\d+)\\s*@C内![可~I的^v$	No restorable edits in the last $1 minutes
^;0^7最&1s*(\\d+)\\s*@C内的@L AI ^v&V~p~8!e新^v&x~I为^P前^1%A	Undo all AI edits from the last $1 minutes? Current file changes will revert to pre-edit backups.
^;0一次^7这\\s*(\\d+)\\s*?u，把~8?t^0?a*n&V$	Rollback all $1 changes and restore files to their pre-session state?
^;0把!n?t AI 改之?a*n&V~p~8!e新^v&x^]%A	Restore "$1" to its pre-AI state? Newer edits will be overwritten.
^;0将!n?t此?a@G^1&V$	Restore "$1" to this backup snapshot?
~P^7\\s*=U^v$	Reverted $1 changes
~P?A\\s*(\\d+)\\s*?u$	Rolled back $1 session changes
^?A~{@1?f\\s*(\\d+)\\s*?u(.*)$	Rollback complete: restored $1 changes$2
~P^7\\s*(\\d+)\\s*处，=U~4!M	Reverted $1 changes, $2 failed: $3
~P撤销;b~8^v$	Reverted $1 file change(s)
~P^7此步，~I;b~8$	Step undone; restored $1 file(s)
^@r%1~4!k~X	 ($1 failed: $2)
~P@j!n$	Restored "$1"
^~7@G@j&2\\d+)\\s*条$	Local File Backup?O1 items
^@Z AI ?-\\s*\\((.+?)\\)\\s*已达到预设上限\\s*(.+)$	Today AI spend ($1) reached daily alert threshold $2
^(.+?)\\s*~a@p!E$	$1 quota probe timed out
~P!-?F30=r;x~z*U)$	Fast 30D scan activ&W$1
^;G^j*U)$	Last sync%2$1
^^6范围*U)$	Export scop&W$1
^?c值!M	Exact: $1
^?c^M!M	Exact cost: $1
^@e日期!M	Peak date: $1
^最长#r\\?K$	Best streak $1d
^(.+?)@I~g$	$1 Tokens
^(.+?)^M\\s*\\((.+)\\)$	$1 Spend ($2)
^(.+?)@U天数$	$1 Active Days
^(.+?)#2@e$	$1 Daily Peak
^(.+?)#s~D$	$1 Top App
^(.+?)#s~9$	$1 Top Model
^(.+?)消息\\/^u\\s*([\\d,]?T$	?X$2 messages/calls
^(.+?)\\s*TOP\\s*~9%z$	$1 Top Models
^(.+?)\\s*TOP\\s*AI\\s*^C%z$	$1 Top AI Apps
^其余项*U?)\\s*\\(([\\d.]+%)\\)$	Other?O1 ($2)
^其余项\\s*([\\d.]+%)$	Others $1
^(.+?)#]图$	$1 breakdown bar
^(.+?)有~g~x$	Active in $1
^(.+?)~v(?:^J~g|~K^O|~9)?~x$	No records in $1
^(.+?)=w归类到具体^J^F$	$1 not linked to a specific project folder
^(.+?%{条@+最重^J比例!L，颜色代表所用 AI ~D~X	$1 (bar scaled to top project; colors denote AI apps)
^^M变化!M	Cost delta: $1
^^M差\\s*(.+)$	Cost diff $1
^相当于?|\\s*([\\d.]+%)$	$1 of yesterday
^~p=/;c@9?L$	Workspace: ?XLast $2 Days
^=3%v于\\s**P@n~|~4$	Last scanned ?XRefresh failed
^较#l\\s*(.+)$	$1 vs MA
^较(.+?)\\s*持平$	Flat vs $1
^较(.+?)\\s*([+-]?>?\\d+%)$	$2 vs $1
^(.+?)无~x$	No data for $1
^(\\d+)\\s*款~K@9%6~9*U)$	$1 app?O2 model?O3
^%6^J&2[\\d,]?T!x*U)$	$1 project?O2 session?O3
^前往%4对!n进行?C$	Verify model "$1" in Usage Analytics
^(.+?)，回车~c@E^i$	?Xpress Enter to open trend comparison
^([\\d,]?T$	$1 calls
^^:已@K!M	~bLoaded: $1
^%X\\s*([\\d.]+ms\\/1k)$	Speed $1
~P~E(?:%P#g)?为!n(?:~F#|?b*o*r)?$	Switched to "$1" mode
^全局呼出^+键&<\\s*(.+)$	Global shortcut set to $1
~P*r^M折算比例为\\s*(\\d+%)$	Relay discount factor set to $1
^%9!p最多放\\s*=U*w?:点!H × ~Z;/加|^z点 × ~Z一项)$	Quick menu holds up to $1 item%uremove one first
~P加入(?:~])?!n$	Added "$1"
^=.?N\\s*(\\S+)\\s*\\((\\d+)s\\)$	PIN: $1 ($2s)
^5 @C=.\\s*(\\S+%{^y!u~X	5-Min PIN $1 (URL copied)
~P^6\\s*(\\S+)\\s*%8至\\s*(.+)$	Exported $1 report to $2
~P^6\\s*(\\S+)\\s*(.+?)@r[\\d,]+)\\s**q）!M	Exported $1 ($2, $3 B): $4
~P~E到!n^e$	Switched theme to "$1"
^切到!n$	Switch to "$1"
^^N;f为!n尺寸$	Orb size set to "$1"
~P~E^N!n$	Orb skin set to "$1"
^@x~F!M	Window mode: $1
^~Z@w^F\\s*(.+)$	Remove authorized folder $1
^~m(?:~E|热切)至\\s*(.+?)(?:\\s*并~0)?*L$	Switching to $1...
~P(?:!z|切至)\\s*(.+?)\\s*并~5~i$	Connected via $1 & copied URL
~P选\\s*(.+?)，!F=]」即连$	Selected ?Xclick Connect to start
^^z填写\\s*(.+?)\\s*!f$	enter $1 token first
^●\\s*(.+?)\\s*~0中*L$	#a$1 Connecting...
^●\\s*(.+?)\\s*~B中*L$	#a$1 Probing...
^●\\s*@g\\s*#(\\d+)(.*)$	#aReconnecting #$1$2
^@g\\s*#(\\d+)$	Retry #$1
^*2@g\\s*#(\\d+)(.*)$	Reconnecting #$1$2
^(\\d+)s\\s*&g$	retry in $1s
^●\\s*(.+?)\\s*出错$	#a$1 Error
^*P&X~R$	?XCloud Bridge Status
^~p~G仍有;b&q@P在~+，~E将终止这些@P，@};J？$	$1 background job(s) running in current folder. Switching will terminate them
^!C^f!M	Allowed prefix: $1
~P收回!n~2!C$	Revoked auto-allow for "$1"
~P~5!n!>=,，;X给=b#T~2=i或~W!G!c$	Copied dynamic quiz for "$1"
~P~5到~u~G;c，;Y从~u~>^X保住~l$	Copied to Desktop ($1*{launch from Desktop next time
~P~5\\s*(.+?)\\s*~l片段~h顺手!F~5#O=s占位符$	Copied $1 snippe;Sclick "Copy Local Key" to fill the key placeholder
~P~5\\s*(.+)$	Copied $1
~P%m!M	Imported: $1
^^B~-!M	System proxy: $1
^~-虚拟网卡~F!M	TUN / Fake-IP mode: $1
^@v&J;c\\s*[｜|]\\s*~-&J!M	Direct 443: $1 | Proxy 443: $2
~P!z@9刚刚看了『(.+)』$	Connec?/Accessed "$1"
^（?最低要求\\s*v([\\w.-]+*x?$	(min required v$1)
^#Y^1有严重问题~h~N&{(.*?)；已%7~0^4，~7~a=0仍可%K^O$	Critical issue in this versi*Vupdate$1; cloud bridge paused, local quota monitor unaffected
^!A断流!/!M	Kill-switch protection tripped: $1
^=3^H~x*U)$	Last crash repor;S$1
^未@S@9锁定\\s*(.+)$	Not install%2Pinned $1
^锁定\\s*(v?[\\d.]+[\\w.-]*)$	Pinned $1
~P^6=X\\s*(.+?)@r.+?*x^x在~G中定位$	Exported diagnostic bundle $1 ($2)
^(.+?)\\s*已^G至\\s*v?([\\w.-]+)$	$1 updated to v$2
^~r~g~z~S\\s*(.+)$	Local usage scanner $1
^^j已#7\\((.+?)\\)~h用~O重推$	Sync expired ($1*{re-push from browser extension
^^j于\\s*(.+)$	Synced $1
~P~Z!n并%a~7#c?U	Removed "$1" and stopped local receiver ($2)
^%a~7#c并~Z卡片?U	Stop receiving & remove card ($1)
^%a~7#c并~Z!n？$	Stop local sync and remove "$1"?
^!L或@k!n$	Show or hide "$1"
^(.+?)\\s*@/已*-并~|$	$1 cred encrypted & refreshed
~P!P\\s*(.+?)\\s*%V@/$	Cleared manual cred for $1
^!Y!n？$	Delete "$1"?
~P!Y!n$	Deleted "$1"
~P~J!n$	Saved "$1"
~P~Z!n$	Removed "$1"
~P~Z\\s+(.+)$	Removed $1
~P(?:&6)?%d!n$	Added "$1"
~P添\\s+(.+)$	Added $1
~P~I!n$	Restored "$1"
~P~c\\s*(.+)$	Opened $1
^~p=l计划@r.+*x#N\\s*(\\d+)\\s*@C后!{&:，睡着后必断联。!I改;_从不;W^K=l^f^9%A	Power plan ($1) sleeps after $2 min on AC power. Set sleep to "Never" or run the no-sleep command.
^Windows #N&:&<永不休眠@r.+*x(.*)%A	Windows AC sleep is set to Never ($1)$2.
^@Y~n@w@A^C!T期仅剩\\?K，%n前!I^g@A以免半途#7%A	Paired OAuth client expires in $1 day(s*{re-pair before leaving.
^!n@.&a=[，@<或~5%k即~L%A	"$1" public QR is read?yscan or copy link.
^!n~j^r码已~<;Q登了同一 Tailscale#F~j扫=E就能~c%A	"$1" QR read?yscan from your phone on the same Tailscale account.
^(\\d+)\\s*台~j!d$	$1 phone(s) online
~P!z\\s*(\\d+)\\s*台@,~j$	$1 Android phone(s) connected
~P@L^>\\s*\\((\\d+)\\/(\\d+)\\)$	All Ready ($1/$2)
^待!q\\s*\\((\\d+)\\/(\\d+)\\)$	Action Needed ($1/$2)
^~p私~k匙;c!h需再次~[~}~]?e~f@.~0或点!]^g&j~X	Active key: $1 (start a public tunnel or rotate below to view full URL)
~P@l\\s*\\((.+)\\)$	Registered ($1)
~P*u~O ID!M	Bound Extension ID: $1
^^d\\s*(\\d+)\\s*^>$	Port $1 Ready
^~7^d\\s*(\\d+)$	Local Port $1
^(.+?%{!d^>(.*=V	$1 (Online$2)
^!n?B@v$	"$1" Phone QR Access
^!n就差一步$	"$1" Almost Ready
^^r#q!M	Access PIN: $1
^同Wi-Fi!U?N\\s*(.+)$	LAN PIN: $1
~P~f!n同 Wi-Fi !U!/$	Enabled LAN PIN gate for "$1"
^同 Wi-Fi ~H码已~<（^b\\s*(?P	LAN QR generated (PIN: $1)
~P@m!n同 Wi-Fi @<&.$	Stopped LAN QR gate for "$1"
^@u@1~7^d\\s*(\\d+)\\s*@|~>，?B^r前^z在~7~>!n%A	Note: Local port $1 is offlin&Wstart "$2" locally before scanning.
~P记住!n的位置$	Saved executable path for "$1"
^~p;m!M	Executable: $1
^^P^d\\s*\\((\\d+)\\)$	Edit Port ($1)
^^P!n*p（1~65535~X	Change port for "$1" (1-65535)
~P^G!n^d为\\s*(\\d+)$	Updated "$1" port to $2
^;0从%e中~Z!n&V=D会卸载你~e!e~K~X	Remove "$1" from list? (Does not uninstall the app)
^=>&2\\d+)\\s*~V$	Running~d$1 acct(s)
^~S!_#8中（约\\s*(\\d+)\\s*秒后?I~X	Engine cooling down (auto-retry in ~$1s)
~P~2*>=>的上游@T（8084!<并^h~o~r^d\\s*(\\d+)\\s*&M~-~w@F=n~>进程%A	Attached to running upstream relay (:8084) via Axon local port $1 without spawning a duplicate process.
^;G^j;c!j连;b~V~X	Last sync: $1 ($2 account(s))
^*c%T@r\\d+)ms~X	Ping OK ($1ms)
^!G!M	Reply: $1
^~7&n&2\\d+)\\s*~9$	Manag%2$1 models
^(\\d+)\\s*~V&2\\d+)\\s*~9$	$1 acct?O2 models
^(.+?%{原\\s*(.+?)\\s*→\\s*现\\s*(.+?=V	$1 (was $2%3now $3)
^(.+?)。已拒覆旧!f~h!F纯净^[」核对%A	$1. Prevented cred overwrit&Wverify in Clean Browser.
^(.+?)\\s*~R（@q，由;H^Q~X	$1 status (read-only, managed in extension)
^~A~5~9名\\s*(.+)$	Click to copy model ID $1
~P~w\\s*(.+?%{^L;b~9并~J^c回滚;u~X	Connected $1 (wrote $2 models & saved encrypted rollback snapshot)
^(.+?)\\s*已是@J~w~R（&F=n^L~X	$1 is already up to date
^(.+?)\\s*~p无可~Z的*a条目!j@:\\s*=U~l~X	No managed entries to remove in $1 ($2 user entries kept)
^~s~w\\s*(.+)$	1-Click Connect $1
^(.+?)\\s*=M@G~I~q$	$1 Legacy Backup Restore
^(.+?)\\s*仅@Y=M;+@G$	$1 only has a legacy full backup
~P按你的显式~q将\\s*(.+?)\\s*;+~I为=M@G$	Restored $1 from legacy full backup
^*j到\\s*(.+?)\\s*的~L=M@G$	No legacy backup found for $1
^(.+?)\\s*(?:^:)?~Z*a^o$	?XRemoval Preview
^将~Z\\s*=U，@:\\s*=U，=U%Q~q$	Will remove $1, keep $2, confirm $3 modified
^将~H~Z!M	Will safely remove: $1
^(.+?)\\s*仅;,=M@G=G^K~2^]$	$1 only has a legacy backup~dauto-overwrite skipped
^(.+?)\\s*~l未发生%J!j@:冲突或无待~Z项~X	$1 config unchanged (conflicts kept or nothing to remove)
~P~H~Z\\s*(.+?)\\s*的\\s*=U~w（@:\\s*=U%F~l(.*=V	Removed $2 managed entries from $1 (kept $3 user entries$4)
^，=U已^P冲突$	, $1 modified conflicts
^;G已^L\\s*(.+?);c!j~2@G并~x~w清单~X	Last integrated into $1: $2 (auto-backed up)
^2\\.\\s*API\\s*~i填!M	2. Base URL: $1
^2\\.\\s*API\\s*@]填;c，!S保持\\s*(.+?)%A	2. API Host: $1 (keep path $2).
^3\\.\\s*推荐~9=W%{@T!{适配;M文长度与~D^u?1）%A	3. advised model: $1 (relay adapts context & tool format auto).
^(.+?%{~y^U~X	$1 (Checking...)
^(.+?)@r\\d+)\\/(\\d+)\\s*;>~X	$1 ($2/$3 passed)
^^h@r\\d+)\\/(\\d+)\\s*;>~X	Passed ($1/$2 green)
^(.+?%{需;C\\s*=U~X	$1 ($2 warning(s))
^#p变动已断流!M	Egress chang%2circuit tripped: $1
^(\\d+)\\s*条^m!A受!/(.*)$	$1 dedicated channel(s) protected$2
~P%m\\s*(\\d+|.+?)\\s*!4$	Imported $1 node(s)
^(.+?)!4$	$1 Node
^掉为\\s*(.+?)^x;n！$	Dropped to $1 — frozen!
^@}!Y!4!n？已绑槽位将解除*u%A	Delete node "$1"? Bound slots will be unassigned.
~P熔断!/!M	Circuit-breaker tripped: $1
~P~>\\s*(\\d+)\\s*条^m!A$	Started $1 dedicated channel(s)
~P^j;b~V&Q~a$	Synced real quota for $1 account(s)
^%T\\s*(\\d?T\\(!-后\\)$	$1 ok (since enable)
^(.+?)\\((\\d+)次\\)$	$1 ($2x)
^(\\d+)\\/(\\d+)次$	$1/$2 calls
^释放?N\\s*(.+)$	Release: $1
^(.+?)=F^/\\((.+)\\)$	$1 Breakdown ($2)
^(?:=L?N)?^h(\\d+)\\s*需!q(\\d+)\\s*未!-(\\d+)\\s*未%o(\\d+)$	Pass ?XFix $2~dOff $3~dUnchecked $4
^(\\d+)\\/(\\d+)\\s*RPM\\s*(\\d+)\\/(\\d+)\\s*%x\\s*(.+)$	$1/$2 RPM~d$3/$4 Conc~d$5
^&b\\((.*?)倒计时\\/12项=L\\/~V\\)$	Details ($1Reset / 12 Checks / Accounts)
~P~y项均%K\\((\\d+)\\/12\\)$	All checked items healthy ($1/12)
^~q(.+?)(\\d+)个~V\\(不~2@5\\);c？$	Confirm $1 on $2 account(s) (no auto-retry): $3?
^~q(.+?)~S？$	Confirm $1 engine?
^~q^0!n？$	Confirm action "$1"?
^!G披露!M	Disclosed cutoff: $1
^&,栈!M	Stack: $1
^&m\\s*([\\d,]?T^u@9最高\\s*(\\d+)\\s*路%x(?:@9均\\s*([\\d.]+)\\s*秒轮询)?@9!S\\s*(.+)$	__FN__7
^^C;<!M	Client UA: $1
^(.+?%{#h置信\\s*(\\d+%=V	$1 (confidence $2)
^;[倾向#h!M	Style traits: $1
^代码;[?N\\s*(.+)$	Code style: $1
^考卷编号?N\\s*(.+)$	Quiz ID: $1
^【~o^Z@o@B】(.+?)\\s*\\((\\d+)\\s*分\\)$	[Axon Remote Capability Eval] $1 ($2 pts)
^;[#h;c\\s*\\|\\s*;F!M	Style: $1 | Source: $2
^^-*l&e!M	Historical drift: $1
^^-@B归档@r\\d+)\\s*条~X	Evaluation Archive ($1)
^!c~{;c@r\\d+)\\s*分~X	Scored: $1 ($2 pts)
^原;<\\s*(.+?)?N$	Raw ID $1:
^(\\d+)\\s*tokens（#A~X	$1 tokens (high)
^(\\d+)\\s*题全^h$	All $1 passed
^(\\d+)\\s*题~4$	$1 failed
^期望!M	Expected: $1
^!B!M	Observed: $1
^均值\\s*(.+)$	Mean $1
^●\\s*!B~L\\s*(\\d+)ms$	#aReachable $1ms
^*3已选\\s*\\((\\d+)\\)$	Batch Verify ($1)
^!d@D~4^x=8;b%N兜底候选*4按实际~9名填写~X	Online fetch fail%2showing $1 common fallback models
^!d@D~4^x@K~r~l中的;b~9$	Online fetch fail%2loaded $1 models from local config
^共@D;b~9（点选单测=k=h多个*3~X	Fetched $1 models (click one, or check up to 6 for batch verify)
^~m@D!n~9%e*L$	Fetching models from "$1"...
^@D%T@1共;b={$	Fetched $1 available models
^走向!M	Route: $1
^*u角色!M	Role: $1
~P@>、?h或#v的~l@r%1!k~X	Inactive, offline, or hidden configs ($1: $2)
^(.+?)\\s*~K!r~C（非外置~k~X	$1 built-in sub (no external API key)
^在\\s*(.+?)\\s*#V\\s*→\\s*(.+)$	In $1%3$2
^~m&t!n@9已*y$	Running SSE speed test on "$1"~dElapsed
^s@9%v SSE ?8&J与纯~<%h@r\\d+)\\s*轮*w.+*x*L$	%uMeasuring TTFT & Decode TPS ($1 round(s), $2)...
^&t*U)$	Speed Tes;S$1
^(\\d+)\\/(\\d+)\\s*轮~}^8$	$1/$2 full SSE rounds
^(\\d+)\\/(\\d+)\\s*轮$	$1/$2 rounds
^非^8整包!8，无#]^8时序?U	Buffered non-streaming reply; no chunk timing ($1)
^%Y未~}#C=G~<#]%h%j?U	Stream incomplete; throughput curve omitted ($1)
~P*y\\s*([\\d.]+)\\s*s*U)$	Elapsed $1?O2
^首个?k到达?U	First chunk arrived ($1)
^#d轮次不评级且(.+)$	Incomplete rounds are unrated and $1
^@e\\s*(.+?)!j扣 TTFT*w?P	Peak $1 (excl. TTFT, $2)
^首块至尾块平均?U	First-to-last chunk mean ($1)
^&h单次%r\\s*([\\d.]+)\\s*ms?U	Max stall $1 ms ($2)
^@n%Y未满足~}多块^8条件*w.+)%A	Sample did not complete multi-chunk SSE stream; $1.
^第\\s*(\\d+)\\s*轮(?:*U))?$	__FN__8
~P收\\s*(\\d+)\\s*块*U)$	$1 chunk?O2
^整体吞吐\\s*(.+)$	Overall $1
^!w\\s*(\\d+)\\s*tok$	$1 tok out
^&h%r\\s*(.+)$	Max stall $1
^多站~B横向^i榜&B计入~}^8^x测\\s*(\\d+)\\s*站&2?P	Multi-Endpoint SSE Leaderboard ($1 vali!2$2)
^仅观察到@y#C信号且至少 2#:?k的~}&t参与;o[；;]\\s*(.+)%A	Only complete SSE streams with protocol EOF and >=2 chunks are ranked; $1.
^【~o\\s*SSE\\s*(?:&t横向^i榜|;}~B)@r.+?*x】(.*)$	[Axon SSE Speed Benchmark ($1)]$2
^【~o~B~x@r.+?*x】(.*)$	[Axon Speed Log ($1)]$2
^【~o?C】(.+)$	[Axon Model verify] $1
^~R;c\\s*\\|\\s*总;D;c\\s*\\|\\s*整体吞吐!M	Status: $1 | Total: $2 | Overall: $3
^#z;c\\s*\\|\\s*~}^8!M	Smoothness: $1 | Complete SSE: $2
^Decode TPS=W%{@e\\s*(.+?)^x扣 TTFT~X	Decode TPS: $1 (Peak $2, excl. TTFT)
^TPOT;c\\s*\\|\\s*ITL %l;c\\s*\\|\\s*&h%r!M	TPOT: $1 | ITL Jitter: $2 | Max Stall: $3
^!a?N(.+?)\\s*\\|\\s*@_?N(.+?)\\s*\\|\\s*;D?N(.+)$	Req: $1 | Ret: $2 | Time: $3
^^h\\((\\d+)\\)?N\\s*(.+)$	Passed ($1): $2
^^H\\((\\d+)\\)?N\\s*(.+)$	Issues ($1): $2
^未^]\\((\\d+)\\)?N\\s*(.+)$	Uncovered ($1): $2
^=x!M	Note: $1
~P按 AI ~K=F@9%6*|~:~s~t与~B(.*)$	Grouped by AI app~d$1 live endpoint(s) ready$2
^%6!r订阅$	$1 built-in sub(s)
^%6@>\\/@m\\/?h已;V$	$1 inactive/offline collapsed
^~m~t!n(?:@9已*y)?*L?$	Verifying "$1"...
^#u&7?_（@W\\s*(\\d+)\\s*tokens~X	Suspected prompt injection ($1 input tokens)
^%K@9无@k&7&B\\s*(\\d+)\\s*tokens~X	Clea=NNo hidden injection ($1 input tokens)
^*y\\s*([\\d.]+s)$	Took $1
^共测\\s*(\\d+)\\s*题@r\\d+)\\s*~4）(.*)$	Tested $1 prompts ($2 failed)$3
~P~2=y该!b&Q={!M	Auto-matched live model: $1
^?8\\s*(\\d+ms)(.*)$	TTFT $1$2
^专业&,取证（6 组单 Token %z、!8头与综合%]&2?P	Forensic Details (6-Prompt Logits, Headers & Finding?O1)
^(.+?)\\s*%G&u$	$1 Deep Recheck
^@p~{@b%1*|，%6@>\\/@m\\/?h已;V$	Probe complete: $1 live, $2 inactive/offline collapsed
^~t~{;c\\s*\\((\\d+)分\\)(.*)$	Verified: $1 ($2 pts)$3
^~m对!n^K\\s*(\\d+)\\s*轮&t*L$	Running $2-round SSE speed test on "$1"...
^~B~{@1Decode\\s**PTTFT\\s*(\\d+ms)*U)$	Speed test done: Decode ?XTTFT $2~d$3
~P@_非^8!8（整体吞吐\\s*(.+?)=G测 TTFT 与%r*w?P	Buffered reply (overall $1, TTFT/jitter N/A, $2)
^~B未~}~{@r.+?)^x@:#6@f*w?P	Speed test incomplete ($1; partial metrics kept, $2)
^@4依次~t;b*|*L$	Auditing $1 live endpoints sequentially...
^~s=L~{@b\\d+)\\/(\\d+)\\s*!b^h(.*)$	Audit done: $1/$2 endpoints passed$3
^%6@>~l已~2;V$	$1 inactive folded
~P?.为\\s**P@D到;b~9，可=h*3$	Detected ?XFetched $2 models.
^!d~9%e不~L^x=8;b兜底候选$	Model list unavailabl&Wshowing $1 common candidates
^@4*3;b~9*L$	Batch verifying $1 models...
^*3~{@b\\d+)\\/%6~9已出&5$	Batch complete: $1/$2 model reports ready
~P#m!n，~k由^B~H@/库~r^c!/$	Saved "$1" to encrypted OS cred vault
~P!s&-!j按~9~2=y@y，预填!k~X	Opened workbench (auto-matched protocol for $1)
^!n原!b#b^x!s&-，;|同款~_~]^X~t$	"$1" endpoint inactiv&Wpaste a relay URL in workbench to verify
^!n为^C&n~T；如需测第三方@s，填好~]~k点@4^X$	"$1" uses client-managed login
^(.+?%{~2选模~X	$1 (Auto Model)
~P*-@r.+?)，;Z@6^O&v~k~X	Encrypted in vault (?Xleave blank to reuse saved key)
~P载入!n#>!F~s~t;W「;}~B」^X$	Loaded "$1"~dclick Verify Model or Run Speed Test
~P@k!n，?b底部;V区!J~I$	Hid "$1"~drestore anytime from the bottom section
^IPC\\s+(\\S+)\\s+仅在~u#-~L$	IPC $1 desktop only
^（原始信息!k~X	 (raw: $1)
^~4!M	Failed: $1
^(.+?)\\s*(\\d+)分$	$1 $2 pts`;
for (let i = B.length - 1; i >= 0; i--) {
  const r = B[i];
  raw = raw.split(r.slice(0, 2)).join(r.slice(2));
}
const cut = raw.indexOf('\n\n');
const d: Record<string, string> = {};
for (const l of raw.slice(0, cut).split('\n')) {
  const t = l.indexOf('\t');
  d[l.slice(0, t)] = l.slice(t + 1);
}
d['自动回滚失败，请手动恢复'] = 'Auto-rollback failed — manual recovery required';
d['新版本启动失败且自动回滚未成功，请按顶部提示手动恢复 Axon.exe.old'] = 'New version failed to launch and auto-rollback failed — follow the banner to restore Axon.exe.old';
d['HTTP/2 兼容防断流'] = 'HTTP/2 anti-drop mode';
d['外部扩展（如 MCP-SuperAssistant-G）可直接填写上方 /mcp 网址，无需额外配置。'] = 'External extensions (e.g. MCP-SuperAssistant-G) can use the /mcp URL above directly.';
d['前往下载新版'] = 'Download update';
d['智枢免费开源 · 禁商用倒卖（付费购得请退款）'] = 'Free & open-source · Non-commercial (request refund if sold)';
d['开源主页'] = 'GitHub';
Object.assign(d, {
  '一键打开': 'Open',
  '去开启 ›': 'Enable ›',
  '新版功能': "What's New",
  '新版功能速达': "What's New",
  '梦境换肤 Prism 工作台 ›': 'Prism Theme Studio ›',
  '跨端动态壁纸工作台': 'Wallpaper Studio',
  '浏览器 Gemini 会员转本地 API': 'Browser Gemini to Local API',
  '模型验真测速': 'Verify & Speed',
  '添加中转站套餐': 'Add Relay Plan',
  '更新与语言设置': 'Updates & Language',
  '未检测到梦境换肤 Prism，请先安装或指定程序': 'Prism not detected; install or pick path first',
  '梦境换肤': 'DreamSkin',
  '多软件动态壁纸、液态玻璃与护眼换肤工作台': 'Multi-app wallpaper, glass & eye-care studio',
  'AGY Lab 接入': 'AGY Lab Connect',
  '一键接入网页额度到 AGY Lab 并核对客户端版本': 'Connect WebQuota to AGY Lab & check version',
  '运行中 · 17420': 'Running · 17420',
  '按需启动': 'On demand',
  '可一键接入': 'Ready to link',
  '一键接入': 'Quick link',
  '10 项能力': '10 Tools',
  '改动对比': 'Diff View',
  '正在加载改动对比…': 'Loading diff preview...',
  '暂无代码变更': 'No code changes',
  '差异格式解析异常，已回退为纯文本安全展示': 'Could not parse diff format; showing safe plain text fallback',
  '文件': 'Files',
  '差异视图操作': 'Diff view actions',
  '自动换行': 'Wrap Lines',
  '全部展开': 'Expand All',
  '全部折叠': 'Collapse All',
  '变更内容较长，仅展示前段预览': 'Diff truncated; showing leading preview only',
  '无文本差异内容': 'No textual diff content',
  '二进制文件变更（不展示文本内容）': 'Binary file changed (text preview omitted)',
  '已修改': 'Modified',
  '新增文件': 'Added',
  '已删除': 'Deleted',
  '重命名': 'Renamed',
  '未跟踪': 'Untracked',
  '本机引擎组件暂不可用': 'Local engine component unavailable',
  '连接上游超时无响应': 'Upstream connection timed out',
  '请求被本机安全策略拦截': 'Request blocked by local security policy',
  '域名解析失败，请检查网络或代理': 'DNS lookup failed; check network or proxy',
  '本地代理端口未连通': 'Local proxy port unreachable',
  '安全证书握手失败': 'TLS certificate handshake failed',
  '登录状态或本地凭证已失效': 'Session or local credentials expired',
  '上游服务返回异常响应': 'Upstream returned an unexpected response',
  '返回数据格式无法识别': 'Unrecognized response format',
  '网络连接中断': 'Network connection interrupted',
  '请求参数校验未通过': 'Request validation failed',
  '请重新确认浏览器已登录并开启扩展同步。': 'Confirm you are signed in and extension sync is enabled.',
  '请先运行网络自诊确认代理与本地连通状态。': 'Run Network Diagnostics to check proxy and connectivity.',
  '可直接重试一次；若反复失败请运行网络自诊。': 'Retry once; run Network Diagnostics if it keeps failing.',
  '未检测到可用网络代理，引擎暂时无法连接上游服务。': 'No working proxy detected; engine cannot reach upstream.',
  '网关进程连续异常退出，正在保护性退避冷却。': 'Gateway exited repeatedly and is backing off to recover.',
  '尚未同步到有效的网页登录态，请在扩展中开启同步。': 'No active browser session synced yet; enable sync in extension.',
  '请检查网络是否稳定后立即重试一次。': 'Check network stability and retry once.',
  '域名解析异常': 'DNS Resolution Failed',
  '无法解析目标域名，请先排查代理或 DNS 配置。': 'Cannot resolve host; check proxy or DNS settings.',
  '安全证书校验失败': 'TLS Certificate Failed',
  'HTTPS 握手未通过，请排查系统时间或代理证书配置。': 'HTTPS handshake failed; check system clock or proxy CA.',
  '本地代理端口不可达或上游请求超时，请检查代理软件状态。': 'Local proxy unreachable or upstream timed out; check proxy app.',
  '引擎已启动，但尚未同步到已登录的 Google 账号。请完成向导第 2 步。': 'Engine is running, awaiting signed-in Google account sync (Step 2).',
  '熔断保护已触发': 'Circuit Breaker Tripped',
  '已恢复异步派活熔断状态，可继续提交新任务': 'Delegate circuit reset; ready for new tasks',
  '取消任务未生效，请刷新列表后确认当前状态': 'Cancel did not take effect; refresh list to verify status',
  '当前卡点': 'Blocker',
  '异步打工子代理': 'Async Delegate Tasks',
  '已熔断': 'Circuit Open',
  '空闲': 'Idle',
  '正在读取异步任务列表…': 'Loading background delegate tasks...',
  '恢复中…': 'Resetting...',
  '一键恢复派活': 'Reset Circuit',
  '请在桌面端恢复熔断状态': 'Reset circuit breaker inside the desktop app',
  '无法读取异步任务状态': 'Unable to Load Delegate Tasks',
  '当前暂无后台打工任务': 'No Background Delegate Tasks',
  '在 IDE 中调用 gemini_dispatch 即可后台派活，超 2 分钟自动转后台运行不中断主对话。': 'Call gemini_dispatch in your IDE to offload work asynchronously without timing out the main chat.',
  '等待写入结果': 'Waiting for result',
  '取消中…': 'Cancelling...',
  '取消任务': 'Cancel Task',
  '请在桌面端取消异步任务': 'Cancel delegate tasks inside the desktop app',
  '已发送取消任务请求': 'Cancel request sent',
  '部分完成': 'Partial',
  '已完成': 'Completed',
  '已取消': 'Cancelled',
  '未知': 'Unknown',
  '默认模型': 'Default Model',
  'AGY Agent Team 插件': 'AGY Agent Team Plugin',
  '第三方可选多代理看板生态插件（只读检测）': 'Optional third-party multi-agent board plugin (read-only detection)',
  // ── v2.6.0 通用 / 分版引导 ──
  '12 项能力': '12 tools',
  'Full 开箱版': 'Full Edition',
  'Full 开箱版专属能力': 'Full Edition Feature',
  '当前为 Lite 精简版，未内置此模块，请下载 Full 开箱版使用': 'This Lite build omits this module; download the Full Edition to use it',
  '搜规则中心 / 多开管理 / 网页额度 / 本地网关 / 远程连接 / 换肤…': 'Search Rules Hub / Multi-Instance / Web Quota / Gateways / Remote / Skins...',
  '搜规则 / 多开 / hark / C1 / Magpie / 网页额度 / 验真 / 换肤…': 'Search Rules / Multi-Instance / hark / C1 / Magpie / Web Quota / Verify / Skins...',
  '返回工具箱': 'Back to Toolbox',
  // ── v2.6.0 规则与提示词中心 (@feature:agent-rules) ──
  '规则中心': 'Rules Hub',
  '规则与提示词中心': 'Rules & Prompts Hub',
  '统一编辑多 Agent 全局与工作区规则、预设库与快照回滚': 'Edit global & workspace rules for AI agents with presets, diffs & snapshots',
  '宽窗编辑': 'Wide Editor',
  '规则与提示词中心 · Full 开箱版专属': 'Rules & Prompts Hub · Full Edition',
  '当前运行的 Lite 精简版为严守 6 MiB 体积上限未内置规则中心。下载 Full 开箱版即可统一管理多 Agent 规则、本地预设库、多文件 Diff 预演与 30 份历史快照回滚。': 'Lite build omits Rules Hub to stay within the 6 MiB limit. Download Full Edition for multi-agent rules, local presets, diff preview, and 30 snapshots.',
  '当前为 Lite 精简版，未内置规则与提示词中心，请下载 Full 开箱版使用': 'Lite build omits Rules & Prompts Hub; download Full Edition to use it',
  '规则与提示词中心需在桌面端运行': 'Rules & Prompts Hub requires the desktop app',
  '打开规则与提示词中心失败': 'Failed to open Rules & Prompts Hub',
  '加载规则中心失败': 'Failed to load Rules Hub',
  '全部': 'All',
  '全局': 'Global',
  '工作区': 'Workspace',
  '多开实例': 'Instances',
  '自定义': 'Custom',
  '已写入': 'Written',
  '预计加载': 'Expected Load',
  '可能被遮蔽': 'Possibly Shadowed',
  '未实机验证': 'Unverified',
  '尚未创建': 'Not Created',
  '无托管区块': 'No Managed Block',
  '托管区块完整': 'Managed Block Clean',
  '托管区块损坏': 'Managed Block Corrupted',
  '检测到嵌套标记': 'Nested Markers Detected',
  '缺少结束标记': 'Missing End Marker',
  '缺少起始标记': 'Missing Begin Marker',
  '托管区块已被外部修改': 'Managed Block Drifted',
  '托管状态未知': 'Block Status Unknown',
  '输入法组字中（已锁定窗口防丢稿）': 'IME Composing (Window Held)',
  '草稿保护同步中…': 'Syncing Draft...',
  '与磁盘基线一致': 'Matches Disk Baseline',
  'MDC 元数据无法静态判断（已停止自动转换，仅允许只读预览或另存）': 'MDC metadata cannot be statically verified (auto-convert paused; read-only preview/save-as only)',
  'MDC Frontmatter 元数据': 'MDC Frontmatter Metadata',
  '已保留原始 YAML Frontmatter 字节': 'Raw YAML frontmatter bytes preserved',
  '读取规则状态失败': 'Failed to Load Rules State',
  '检测到未完成的多文件写入事务': 'Pending Multi-File Transaction Detected',
  '安全回滚未外改项': 'Safe Rollback Unmodified Files',
  '忽略此事务': 'Dismiss Transaction',
  '检测到磁盘文件已被外部修改（已废止旧写入计划并保留双方正文）': 'Disk file modified externally (old plan invalidated; both versions preserved)',
  '你的当前草稿未丢失，可先对比磁盘最新版本后再决定重新预览或放弃草稿。': 'Your draft is preserved. Compare with the disk version before re-previewing or discarding.',
  '查看磁盘原文': 'View Disk Content',
  '磁盘最新正文': 'Latest Disk Content',
  '你的当前草稿': 'Your Current Draft',
  '采用磁盘版本并放弃草稿': 'Use Disk Version & Discard Draft',
  '正在发现本机规则目标…': 'Discovering local rule targets...',
  '当前筛选下暂无规则目标': 'No rule targets match this filter',
  '+ 注册自定义路径': '+ Register Custom Path',
  '请在左侧选择一个规则目标开始查看或编辑': 'Select a rule target on the left to view or edit',
  '写入模式': 'Write Mode',
  '托管区块同步（推荐）': 'Managed Block Sync (Recommended)',
  '整文件镜像覆盖': 'Full File Mirror',
  '撤回托管区块': 'Withdraw Managed Block',
  '跨进程恢复草稿': 'Persist Draft Across Restarts',
  '确认写入': 'Confirm Write',
  '重新读取磁盘': 'Reload from Disk',
  '放弃草稿': 'Discard Draft',
  '写入完成': 'Write Complete',
  '部分目标写入成功（Partial Success）': 'Partial Write Success',
  '写入未完成': 'Write Incomplete',
  '已跳过': 'Skipped',
  '冲突未写': 'Conflict (Skipped)',
  '安全回滚本次未外改项': 'Safe Rollback Unmodified Targets',
  '存在冲突，需先手动处理': 'Conflicts Require Manual Review',
  '校验通过，可确认写入': 'Verified, Ready to Commit',
  '历史基线': 'Baseline',
  '磁盘当前内容': 'Current Disk Content',
  '草稿预期内容': 'Expected Draft Content',
  '起始字节': 'Start Byte',
  '结束字节': 'End Byte',
  '按手动圈定区间重新预览修复': 'Re-Preview Manual Span Repair',
  '添加本地预设目录路径…': 'Add local preset folder path...',
  '添加目录': 'Add Folder',
  '草稿另存为预设': 'Save Draft as Preset',
  '暂无本地预设文件，可添加本机提示词目录或将当前草稿另存为预设': 'No local presets yet. Add a prompt folder or save the current draft as a preset.',
  '预览': 'Preview',
  '载入草稿': 'Load into Draft',
  '删': 'Del',
  '当前目标暂无历史快照，首次写入后将自动保留最近 30 份': 'No snapshots yet. Up to 30 snapshots are kept automatically after writing.',
  '事务保护': 'Tx Protected',
  '对比并预演还原': 'Diff & Preview Restore',
  '注册自定义规则路径（.md / .txt / .mdc）': 'Register Custom Rule Path (.md / .txt / .mdc)',
  '输入完整文件路径（拒绝受保护目录与符号链接）': 'Full file path (protected paths & symlinks blocked)',
  '显示名称（可选）': 'Display Label (Optional)',
  '注册目标': 'Register Target',
  '有界工作区扫描（仅只读发现，不授写权）': 'Bounded Workspace Scan (Read-Only Discovery)',
  '扫描根目录路径（跳过 node_modules/.git/target/dist）': 'Root folder to scan (skips node_modules/.git/target/dist)',
  '取消扫描': 'Cancel Scan',
  '开始扫描': 'Start Scan',
  '正在有界扫描（上限 200 项 / 5 秒）…': 'Scanning (limit 200 items / 5s)...',
  '已登记': 'Registered',
  '登记为目标': 'Register Target',
  '规则目标': 'Rule Targets',
  '+ 路径': '+ Path',
  '扫描': 'Scan',
  '筛选 Agent、作用域或路径…': 'Filter by agent, scope, or path...',
  '在此编辑纯文本规则或提示词正文（正文绝不触发界面翻译，自动监测不可见字符与字节预算）…': 'Edit plain-text rules or prompts here (content is never auto-translated; invisible chars & budget checked live)...',
  '本地预设库': 'Local Presets',
  '历史快照（30）': 'Snapshots (30)',
  '检测到正在使用输入法组字，已暂缓隐藏窗口以防丢稿，请完成输入后再关闭。': 'IME composition in progress; window hide paused to protect your draft.',
  '最新草稿尚未同步确认，已保持窗口开启防止丢稿，请稍后重试。': 'Latest draft not yet confirmed; window kept open to prevent data loss.',
  // ── v2.6.0 客户端多开管理器 (@feature:multi-instance) ──
  '客户端多开管理器': 'Multi-Instance Manager',
  '多开管理': 'Multi-Instance',
  '为 16 款 AI IDE 与 CLI 创建隔离账号实例与桌面快启': 'Isolated multi-account instances & shortcuts for 16 AI IDEs and CLIs',
  '16 款适配': '16 Adapters',
  '客户端多开管理器 · Full 开箱版专属': 'Multi-Instance Manager · Full Edition',
  '当前运行的 Lite 精简版为严守 6 MiB 体积上限未内置多开管理器。下载 Full 开箱版即可获得 16 款 AI 客户端隔离多开、桌面快捷启动与 ZCode 防串号修复。': 'Lite build omits Multi-Instance Manager to stay within 6 MiB. Download Full Edition for 16 isolated client adapters, desktop shortcuts, and ZCode repair.',
  '加载多开管理器模块失败': 'Failed to load Multi-Instance Manager',
  'Tier 1 · 参数级隔离': 'Tier 1 · Flag-Isolated',
  'VS Code / Electron 原生数据与扩展目录分离': 'Native user-data and extensions directory isolation',
  'Tier 2 · 专用环境变量': 'Tier 2 · Dedicated Env',
  '通过独立数据目录环境变量隔离，需留意主配置防串号': 'Isolated via dedicated data-dir env vars; check main config anti-bleed',
  'Tier 3 · CLI 配置根': 'Tier 3 · CLI Config Root',
  '纯环境变量隔离，支持多终端并发与独立规则': 'Pure env-var isolation with concurrent terminals & per-instance rules',
  'Tier 4 · 受限自定义模板': 'Tier 4 · Restricted Custom',
  '实验性自定义启动模板，受目标程序单实例锁限制': 'Experimental custom launch template subject to app single-instance locks',
  '标准安装': 'Standard',
  '便携版': 'Portable',
  '未检测到': 'Not Detected',
  '待定位': 'Unlocated',
  '运行中': 'Running',
  '未运行': 'Stopped',
  '运行态未知': 'Status Unknown',
  '异常': 'Error',
  '桌面快启正常': 'Shortcut OK',
  '未建桌面快启': 'No Shortcut',
  '快启已失效': 'Stale Shortcut',
  '应用内启动': 'In-App Launch',
  '体检正常': 'Healthy',
  '体检': 'Health Check',
  'ZCode 修复': 'ZCode Repair',
  '+ 新建实例': '+ New Instance',
  '新建隔离实例': 'New Isolated Instance',
  '收起': 'Collapse',
  '目标客户端（16 款适配器）': 'Target Client (16 Adapters)',
  '实例名称': 'Instance Name',
  '例如：Cursor 工作号': 'e.g. Cursor Work',
  '隔离数据根目录（严禁与其他实例重叠或嵌套）': 'Isolated Root Directory (No Overlap or Nesting)',
  '例如：D:\\AxonInstances\\cursor-work': 'e.g. D:\\AxonInstances\\cursor-work',
  '客户端程序路径（留空使用自动探测）': 'Client Executable Path (Blank = Auto-Detect)',
  '自动探测或填写 .exe / .app 路径': 'Auto-detect or enter .exe / .app path',
  '高级选项：白名单参数与进程环境变量': 'Advanced: Allowlisted Args & Process Env',
  '每行一条启动参数（按适配器白名单校验，禁止 shell 串）': 'One launch arg per line (allowlist validated; no shell strings)',
  '每行一条 KEY=VALUE（禁止覆写系统关键环境变量）': 'One KEY=VALUE per line (critical system env vars blocked)',
  '创建桌面原生快捷方式（仅调用 Axon 快启参数，不改第三方主配置）': 'Create native desktop shortcut (uses Axon fast-launch flag; never patches third-party configs)',
  '干跑预检通过': 'Preflight Passed',
  '干跑预检发现冲突，请修正后再创建': 'Preflight Found Conflicts — Fix Before Creating',
  '检测到 ZCode 主配置存在 dataBaseDir 重定向冲突': 'ZCode main setting.json dataBaseDir redirect conflict detected',
  '打开独立 ZCode 修复预演': 'Open Standalone ZCode Repair Preview',
  '预检中…': 'Checking...',
  '干跑预检': 'Dry-Run Preflight',
  '创建中…': 'Creating...',
  '确认创建实例': 'Create Instance',
  'ZCode 主配置独立修复预演与还原': 'ZCode Main Config Repair Preview & Restore',
  '正在只读核查 ZCode setting.json 与进程状态…': 'Inspecting ZCode setting.json and running processes...',
  '可在桌面端执行 ZCode 主配置只读预演：绝不强杀进程，先备份再最小变更。': 'Run read-only ZCode repair preview in the desktop app: never force-kills processes, backs up first.',
  '重新预演': 'Re-Preview',
  '配置文件': 'Config File',
  '原 dataBaseDir': 'Current dataBaseDir',
  '未设置（无重定向）': 'Not Set (No Redirect)',
  '修复后目录': 'Post-Repair Directory',
  '恢复默认独立目录': 'Restore Default Isolated Directory',
  '历史影响': 'History Impact',
  '仅移除共享重定向键，原有历史文件保留': 'Removes redirect key only; existing history files remain untouched',
  '进程状态': 'Process Status',
  '检测到 ZCode 正在运行（需先手动退出）': 'ZCode is running (exit it manually first)',
  '已退出': 'Stopped',
  '归属核验': 'Ownership Check',
  '已确认': 'Verified',
  '未确认（禁止自动写入）': 'Unverified (Write Blocked)',
  '重新检查': 'Re-Check',
  '确认备份并执行修复': 'Backup & Apply Repair',
  '可还原的历史备份': 'Available Backups to Restore',
  '一键还原': 'Restore',
  '一键启动': 'Launch',
  '启动中…': 'Launching...',
  '编辑该实例规则': 'Edit Instance Rules',
  '实例规则（Full）': 'Instance Rules (Full)',
  '建桌面快启': 'Create Shortcut',
  '重建快启': 'Rebuild Shortcut',
  '重命名/重定位': 'Rename / Relocate',
  '重命名实例': 'Rename Instance',
  '重新定位程序路径': 'Relocate Executable Path',
  '重新定位隔离根目录': 'Relocate Isolated Root',
  '保存变更': 'Save Changes',
  '默认仅解除智枢关联并移除桌面快启，账号数据目录原样保留。': 'By default, only unlinks from Axon and removes the shortcut; account data stays intact.',
  '同时将受管数据目录移入系统回收站（二次确认）': 'Also move managed data directory to Recycle Bin (explicit confirmation)',
  '确认移入回收站并删除': 'Move to Recycle Bin & Remove',
  '确认解除关联': 'Confirm Unlink',
  '未能确认目录受管归属标记，仅允许解除关联并保留数据': 'Managed ownership marker unverified; only unlinking is allowed',
  '实例正在运行，请先退出客户端后再决定是否移入回收站': 'Instance is running; close the client before moving data to Recycle Bin',
  '运行状态未知，为防误删运行中数据已禁止回收站操作': 'Runtime status unknown; Recycle Bin action blocked for safety',
  '支持客户端目录': 'Supported Clients Catalog',
  '收起目录': 'Collapse Catalog',
  '展开全部': 'Expand All',
  '新建': 'New',
  '读取多开实例失败': 'Failed to Load Multi-Instance State',
  '重试建快启': 'Retry Shortcut',
  '知道了': 'Got It',
  '正在探测本机 AI 客户端与多开实例…': 'Detecting local AI clients and instances...',
  '尚未创建多开隔离实例': 'No Isolated Instances Yet',
  '为 Cursor、VS Code、ZCode、Claude Code 等 16 款客户端分配独立数据目录，互不串号并支持一键桌面快启。': 'Create isolated data directories for 16 clients including Cursor, VS Code, ZCode, and Claude Code with desktop fast-launch.',
  '新建第一个隔离实例': 'Create First Instance',
  '预演修复': 'Preview Repair',
  '今日均速': 'Today Avg',
  '周期均速': 'Period Avg',
  '<1 字/分': '<1 tok/m',
  '实时输出速率（合并智枢 MCP、本机 AI 客户端与网页中继）': 'Live output rate (Axon MCP + local AI clients + WebQuota relay)',
  '当前暂无实时流式输出，展示今日平均速率；有活跃调用时自动切回实时速率': 'No active stream right now — showing today\'s average rate; switches back to live rate on activity',
  '当前暂无实时流式输出，展示本周期活跃日均速；有活跃调用时自动切回实时速率': 'No active stream right now — showing active-day average rate; switches back to live rate on activity',
  '当前暂无活跃输出': 'No active output right now',
});
export const EN_DICT: Readonly<Record<string, string>> = d;
const pList: LocalePattern[] = raw.slice(cut + 2).split('\n').map((l): LocalePattern => {
  const t = l.indexOf('\t');
  const v = l.slice(t + 1);
  return [new RegExp(l.slice(0, t)), v.startsWith('__FN__') ? F[Number(v.slice(6))] : v];
});
pList.push([
  /^新版本启动未通过自检且自动回滚未成功(.*?)。请关闭智枢后将目录中的 Axon\.exe\.old 改名为 Axon\.exe（data\/ 数据不受影响）。$/,
  (_, detail) => `The updated version failed startup self-check and auto-rollback failed${detail}. Close Axon and rename Axon.exe.old back to Axon.exe (your data/ folder is untouched).`,
]);
pList.push([
  /^发现新版本 v([0-9A-Za-z._-]+) · 查看$/,
  (_, ver) => `Update v${ver} available · View`,
]);
pList.push([
  /^文件差异\s+(.+)$/,
  (_, filePath) => `File diff ${filePath}`,
]);
pList.push([
  /^上游服务返回异常状态 HTTP\s+(\d{3})$/,
  (_, code) => `Upstream returned HTTP ${code}`,
]);
pList.push([
  /^后台任务已连续失败\s+(\d+)\s*次，系统已暂停派活防止空耗。恢复前请先确认网页额度在线。$/,
  (_, count) => `Background tasks failed ${count} times in a row; dispatch is paused. Confirm Web Quota is online before resetting.`,
]);
pList.push([
  /^运行中\s+(\d+)$/,
  (_, count) => `${count} Running`,
]);
pList.push([
  /^更新于\s+(.+)$/,
  (_, when) => `Updated ${when}`,
]);
pList.push([
  /^未检测到 AGY Agent Team 插件（仅只读检测，零 Node 产物打包）。如需使用请前往官方开源仓库安装：(\S+)$/,
  (_, url) => `AGY Agent Team plugin not detected (read-only check, zero Node payload bundled). Install from: ${url}`,
]);
pList.push([
  /^只读检测到 AGY Agent Team (\S+)（已达到参考版本 (\S+)）。不触发自动下载或覆盖升级；开源仓库：(\S+)$/,
  (_, ver, pinned, url) => `Detected AGY Agent Team ${ver} (meets ref ${pinned}, read-only). No auto-upgrade; repo: ${url}`,
]);
pList.push([
  /^只读检测到 AGY Agent Team ([^，]+)，低于参考版本 ([^。]+)。不触发自动升级，请前往官方开源仓库手动更新：(\S+)$/,
  (_, ver, pinned, url) => `Detected AGY Agent Team ${ver} (below ref ${pinned}). No auto-upgrade; update manually at ${url}`,
]);
pList.push([
  /^已检测到 agent-team\/plugin\.json，但未能识别版本号。仅只读检测，请参考：(\S+)$/,
  (_, url) => `Found agent-team/plugin.json, version unrecognized (read-only check). See: ${url}`,
]);
pList.push([
  /^AGY Agent Team 仅支持只读版本检测，无独立发布者验签前不自动下载安装，请参考：(\S+)$/,
  (_, url) => `AGY Agent Team supports read-only version detection only (no auto-download without signed publisher). See: ${url}`,
]);
pList.push([
  /^AGY Agent Team 仅支持只读检测，请在 Antigravity \/ AGY Lab 中使用；开源仓库：(\S+)$/,
  (_, url) => `AGY Agent Team supports read-only detection only; use it inside Antigravity / AGY Lab. Repo: ${url}`,
]);
pList.push([/^运行中 · (\d+) 实例$/, (_, n) => `Running · ${n} inst`]);
pList.push([/^已建 (\d+) 实例$/, (_, n) => `${n} instances`]);
pList.push([/^运行中 (\d+) \/ (\d+)$/, (_, r, t) => `${r}/${t} Running`]);
pList.push([/^(\d+) 个实例$/, (_, n) => `${n} instances`]);
pList.push([/^(\d+) 款$/, (_, n) => `${n} clients`]);
pList.push([/^体检异常 · (\d+)$/, (_, n) => `Health Error · ${n}`]);
pList.push([/^需留意 · (\d+)$/, (_, n) => `Warnings · ${n}`]);
pList.push([/^启动 (\d+) ms$/, (_, ms) => `Launch ${ms} ms`]);
pList.push([/^(\d+) 字符$/, (_, n) => `${n} chars`]);
pList.push([/^(\d+) 行$/, (_, n) => `${n} lines`]);
pList.push([/^未保存草稿 · v(\d+)（已保护）$/, (_, v) => `Unsaved Draft · v${v} (Protected)`]);
pList.push([/^预览差异（(\d+) 目标）$/, (_, n) => `Preview Diff (${n})`]);
pList.push([/^一次性写入预演（(\d+) 个物理目标）$/, (_, n) => `One-Shot Write Preview (${n} physical targets)`]);
pList.push([/^最大深度 (\d+)$/, (_, d) => `Max Depth ${d}`]);
pList.push([
  /^检测到 (\d+) 处不可见或双向控制字符（Cc\/Cf\/Zl\/Zp），写入前请仔细核对$/,
  (_, n) => `Detected ${n} invisible/bidi control characters (Cc/Cf/Zl/Zp); inspect carefully before writing`,
]);
pList.push([/^托管区块冲突：(.+)$/, (_, lbl) => `Managed Block Conflict: ${lbl}`]);
export const EN_PATTERNS: ReadonlyArray<LocalePattern> = pList;
