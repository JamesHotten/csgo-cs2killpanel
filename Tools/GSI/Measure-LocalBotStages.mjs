// Run after Stop: node Measure-LocalBotStages.mjs RUN PID-TIMESTAMP [PID-TIMESTAMP ...]
// One local player only. Never export names, raw log lines, positions or account IDs.
import fs from 'node:fs';
import path from 'node:path';
import {matchTimes} from './cf-evidence.mjs';
const [id,...parts]=process.argv.slice(2);
if(!/^\d{8}-\d{6}$/.test(id) || !parts.length || new Set(parts).size!==parts.length ||
   parts.some(x=>!/^\d+-\d{13}$/.test(x))) throw Error('Expected run and unique replay keys');
const dir=path.resolve(import.meta.dirname,'../../Output/LiveR17',id);
const diag=path.join(process.env.LOCALAPPDATA,'Packages/KillConfirmGameBar.Overlay_5jgcw66eyez0m/LocalState/Diagnostics');
const read=file=>fs.readFileSync(file,'utf8').replace(/^\uFEFF/,'').trim();
const local=name=>read(path.join(dir,name));
const base=JSON.parse(local('baseline.json'));
const {start}=JSON.parse(local('launch.json'));
const tickets=[...(fs.existsSync(path.join(dir,'prior-tickets.txt'))?local('prior-tickets.txt').split(/\s+/):[]),local('ticket.txt')];
if(!tickets.every(x=>/^\d{13}$/.test(x)) || read(path.join(diag,'record-gsi.txt'))!=='0') throw Error('Stop recording first');
function rows(name,optional=false) {
    const file=path.join(diag,name+'.jsonl');
    if(optional&&!fs.existsSync(file)) return [];
    return read(file).split(/\r?\n/).filter(Boolean).map(JSON.parse);
}
const groups=new Map(),events=[],audio=[];
const kinds=['kill','bomb_plant','bomb_defuse'];
for(const t of tickets) {
    for(const w of rows('widget-'+t,true)) {
        if(!kinds.includes(w.kind)) continue;
        const key=w.kind+':'+w.published_ms;
        if(!groups.has(key)) groups.set(key,{at:w.published_ms,kind:w.kind,stages:[]});
        groups.get(key).stages.push(w.stage);
    }
    for(const pid of new Set(parts.map(x=>x.split('-')[0]))) {
        for(const a of rows('audio-'+pid+'-'+t,true)) {
            if(a.stage==='queued_sink'&&kinds.includes(a.kind)) audio.push({at:a.unix_ms,kind:a.kind,pid});
        }
    }
}
let end=start;
for(const part of parts) {
    const [pid,stamp]=part.split('-');
    if(+stamp<start || !tickets.some(t=>+stamp>=+t && +stamp<=+t+1800000)) throw Error('Replay outside pilot');
    let state;
    for(const row of rows('replay-'+part)) {
        const at=+stamp+row.ms;
        end=Math.max(end,at);
        if(row.gsi) state=row.gsi.player?.state;
        if(row.event) events.push({at,kind:row.event,pid,kills:state?.round_kills,hp:state?.health,
            grenade:!!row.grenade,knife:!!row.knife,wall:!!row.wallshot,hs:!!row.headshot,reward:row.reward});
    }
}
events.sort((a,b)=>a.at-b.at);
const focus=events.filter(e=>kinds.includes(e.kind));
const server=[],folder=path.join(base.root,'killconfirm_logs');
let attempt;
for(const file of fs.readdirSync(folder).sort()) {
    if(base.logs.includes(file)||!/^\d{4}_\d\d_\d\d_\d{6}(?:_\d+)?\.log$/.test(file)) continue;
    for(const line of read(path.join(folder,file)).split(/\r?\n/)) {
        const m=/^L (\d+)\/(\d+)\/(\d+) - (\d+):(\d+):(\d+): (.*)$/.exec(line);
        if(!m)continue;
        const [,mo,d,y,h,min,s,msg]=m,at=new Date(+y,mo-1,+d,+h,+min,+s).getTime();
        if(at<start-999 || at>end+1000)continue;
        if(msg.includes('World triggered "Round_Start"'))attempt=null;
        if(msg.startsWith('Team "CT" triggered "SFUI_Notice_Bomb_Defused"')) {
            if(attempt && Math.abs(at-attempt.at-(attempt.kit?5000:10000))<=1000)
                server.push({at,kind:'bomb_defuse',label:attempt.kit?'有钳拆包':'无钳拆包'});
            attempt=null;
        }
        if(!/^"[^"]*<\d+><\[U:1:\d+\]><(?:CT|TERRORIST)>"/.test(msg))continue;
        const begin=/triggered "Begin_Bomb_Defuse_(With|Without)_Kit"/.exec(msg);
        if(begin)attempt={at,kit:begin[1]==='With'};
        if(msg.includes('triggered "Planted_The_Bomb"'))server.push({at,kind:'bomb_plant',label:'安包'});
        const k=/ killed .* with "([\w-]+)"(?: \(([^)]*)\))?/.exec(msg);
        if(k)server.push({at,kind:'kill',label:k[1],wall:/\bpenetrated\b/.test(k[2]),hs:/\bheadshot\b/.test(k[2])});
    }
}
// Server stamps have second resolution. Do not force matches on bursts.
for(const kind of kinds) {
    const list=focus.filter(e=>e.kind===kind);
    const other=server.filter(e=>e.kind===kind);
    const matches=matchTimes(list.map(e=>e.at),other.map(x=>x.at+500),[650,1200]);
    for(const [i,j] of matches) {list[i].server=other[j];other[j].used=true;}
    for(const item of [...groups.values(),...audio].filter(x=>x.kind===kind)){
        const near=list.filter(e=>(!item.pid||e.pid===item.pid)&&Math.abs(item.at-e.at)<=(item.pid?100:25));
        if(near.length!==1)continue;
        const e=near[0];
        if(item.pid)e.queued=(e.queued??0)+1;
        else(e.stages??=[]).push(...item.stages);
    }
}
const time=at=>new Date(at).toTimeString().slice(0,8)+'.'+String(at%1000).padStart(3,'0');
const count=(e,key)=>e.stages?.filter(x=>x===key).length??0;
const log=['# CS2 本地机器人 · '+id,'',
    '服务器时间精度为秒；同类事件仅在时间唯一匹配时关联，未匹配需复核。拆包依据个人开始记录、持续时间和 CT 拆包胜利联合判断。',
    'GSI 列是事件前最近一帧的击杀数/生命值，不能单独证明接管。入队不代表听到，绘制记录不代表屏幕可见。无小组件记录用 — 表示。','',
    '| 服务时间 | 服务器 | 服务识别 | 奖励 | GSI | 音频入队 | 接收/启动/首帧/过期 | 拆包相对胜利 ms |',
    '|---|---|---|---:|---|---:|---|---:|'];
for(const e of focus) {
    const ref=e.server;
    const win=e.kind==='bomb_defuse'&&events.find(x=>x.kind==='round_win'&&Math.abs(x.at-e.at)<2000);
    const flags=v=>(v.wall?' 穿墙':'')+(v.hs?' 爆头':'');
    const type=e.kind==='kill'?(e.grenade?'雷杀':e.knife?'刀杀':'枪杀')+flags(e):e.kind;
    const stages=e.stages?['receive','cf_start_main','cf_draw_main','cf_expired_main'].map(k=>count(e,k)).join('/'):'—';
    log.push('| '+[time(e.at),ref?ref.label+flags(ref):'未匹配',type,e.reward,(e.kills??'?')+'/'+(e.hp??'?'),e.queued??0,stages,win?e.at-win.at:'—'].join(' | ')+' |');
}
const summary={server:server.length,service:focus.length,matched:focus.filter(e=>e.server).length,
    queuedOnce:focus.filter(e=>e.queued===1).length,receivedTwice:focus.filter(e=>count(e,'receive')===2).length,
    missingTrace:focus.filter(e=>!e.stages).length,drawn:focus.filter(e=>count(e,'cf_draw_main')).length};
log.push('','服务器 '+summary.server+' 条，服务 '+summary.service+' 条，唯一关联 '+summary.matched+' 条。双接收 '+summary.receivedTwice+' 条，无组件记录 '+summary.missingTrace+' 条，有主动画首帧 '+summary.drawn+' 条。');
for(const x of server.filter(x=>!x.used))log.push('','未关联：'+time(x.at)+' '+x.label);
fs.writeFileSync(path.join(dir,'stages.md'),log.join('\n')+'\n');
console.log(summary);
