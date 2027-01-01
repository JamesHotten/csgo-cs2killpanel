// Read only the specified pilot and service. Do not export names, Steam IDs or raw GSI.
import fs from 'node:fs';
import path from 'node:path';
import {cfEvidence,matchTimes} from './cf-evidence.mjs';
const [id, pid] = process.argv.slice(2);
if (!/^\d{8}-\d{6}$/.test(id) || !/^\d+$/.test(pid)) throw Error('Expected RUN ID and service PID');
const dir = path.resolve(import.meta.dirname, '../../Output/LiveR17', id);
const diag = path.join(process.env.LOCALAPPDATA, 'Packages/KillConfirmGameBar.Overlay_5jgcw66eyez0m/LocalState/Diagnostics');
const read = file => fs.readFileSync(file, 'utf8').replace(/^\uFEFF/, '');
const saved = name => read(path.join(dir, name));
const base = JSON.parse(saved('baseline.json'));
const launch = JSON.parse(saved('launch.json'));
const tickets = [ ...(fs.existsSync(path.join(dir,'prior-tickets.txt')) ? saved('prior-tickets.txt').trim().split(/\s+/) : []), saved('ticket.txt').trim()];
if (!tickets.every(t => /^\d{13}$/.test(t))) throw Error('Invalid recording marker');
if (read(path.join(diag,'record-gsi.txt')).trim() !== '0') throw Error('Stop recording first');
const time = t => new Date(t).toTimeString().slice(0,8) + '.' + String(t%1000).padStart(3,'0');
const lines = name => read(path.join(diag,name)).trim().split(/\r?\n/).filter(Boolean).map(l=>JSON.parse(l));
const optional = name => fs.existsSync(path.join(diag,name)) ? lines(name) : [];
const widget = tickets.flatMap(t => optional('widget-'+t+'.jsonl'));
const snapshots = fs.existsSync(path.join(dir,'windows.jsonl')) ? saved('windows.jsonl').trim().split(/\r?\n/).map(JSON.parse) : [];
const cf = cfEvidence(widget,snapshots).map(x=>({...x,at:time(x.at)}));
const audio = tickets.flatMap(t => optional('audio-'+pid+'-'+t+'.jsonl'));
const chunks = fs.readdirSync(diag).filter(name => name.startsWith('replay-'+pid+'-') && /-\d{13}\.jsonl$/.test(name))
    .map(name => ({name,start:Number(name.slice(-19,-6))}))
    .filter(f=>f.start>=launch.start && f.start<=Number(tickets.at(-1))+1800000).sort((a,b)=>a.start-b.start);
if (!chunks.length || chunks.length>tickets.length) throw Error('Missing or ambiguous recording; check PID');
const events=[], gained=[], intervals=[];
for (const {name,start} of chunks) {
    let last, frames=0, first, end;
    for (const row of lines(name)) {
        const at=start+row.ms;
        if(row.event) events.push({at,kind:row.event});
        if(!row.gsi) continue;
        frames++; first??=at; end=at;
        const p=row.gsi.player, kills=p?.state?.round_kills;
        if(!p || !Number.isInteger(kills)) {last=undefined;continue;}
        const key=JSON.stringify([row.gsi.map?.round,p.steamid,p.observer_slot,p.team,p.spectarget]);
        if(last?.key===key && kills>last.kills) {
            const weapon=Object.values(p.weapons??{}).find(w=>w.state==='active')?.name?.replace(/^weapon_/,'');
            gained.push({at,delta:kills-last.kills,slot:p.observer_slot,team:p.team,weapon});
        }
        last={key,kills};
    }
    if(!frames) throw Error('Empty replay');
    intervals.push({frames,first,end});
}
const logDir=path.join(base.root,'killconfirm_logs');
const rounds=[], kills=[];
const limit=intervals.at(-1).end+10000;
for (const file of fs.readdirSync(logDir).sort()) {
    if(base.logs.includes(file)||!/^\d{4}_\d\d_\d\d_\d{6}(?:_\d+)?\.log$/.test(file)) continue;
    for(const line of read(path.join(logDir,file)).split(/\r?\n/)) {
        const m=/^L (\d+)\/(\d+)\/(\d+) - (\d+):(\d+):(\d+): (.*)$/.exec(line);
        if(!m) continue;
        const [,mo,d,y,h,mi,s,msg]=m, at=new Date(+y,mo-1,+d,+h,+mi,+s).getTime();
        if(at<launch.start || at>limit) continue;
        if(msg.includes('World triggered "Round_Start"')) rounds.push({start:at,kills:0,plants:0});
        const r=rounds.at(-1);
        if(!r || r.end) continue;
        if(msg.includes('World triggered "Round_End"')) r.end=at;
        if(msg.includes('triggered "Planted_The_Bomb"')) r.plants++;
        const k=/<(CT|TERRORIST)>" .* killed ".* with "([a-z0-9_]+)"/i.exec(msg);
        if(k) {r.kills++;kills.push({at,team:k[1]==='CT'?'CT':'T',weapon:k[2]});}
    }
}
const tally=(rows,label)=>Object.fromEntries([...new Set(rows.map(r=>r[label]))].map(k=>[k,rows.filter(r=>r[label]===k).length]));
const sent=events.filter(e=>e.kind==='kill').map(e=>e.at);
const received=[...new Set(widget.filter(x=>x.kind==='kill'&&x.stage==='receive').map(x=>x.published_ms))];
const sentIndex=matchTimes(gained.map(g=>g.at),sent);
const receiptIndex=matchTimes(sent,received,[10,25]);
const audioStarts=audio.filter(x=>x.kind==='kill'&&x.stage==='requested').map(x=>x.unix_ms);
const audioIndex=matchTimes(received,audioStarts,[3,10]);
const checks=gained.map((g,i)=>{
    const candidates=kills.filter(k=>k.team===g.team && k.weapon===g.weapon && k.at<=g.at && g.at<k.at+1000);
    const replayAt=sent[sentIndex.get(i)]??null;
    const at=received[receiptIndex.get(sentIndex.get(i))]??null;
    const w=widget.filter(x=>x.kind==='kill' && at!=null && x.published_ms===at);
    const request=audioIndex.get(receiptIndex.get(sentIndex.get(i)));
    const a=request==null?[]:audio.filter(x=>x.kind==='kill' && x.unix_ms>=audioStarts[request] &&
        x.unix_ms<=at+250 && x.unix_ms<(audioStarts[request+1]??Infinity));
    const offset=(rows,stage)=>rows.filter(x=>x.stage===stage).map(x=>x.unix_ms-at);
    return {time:time(g.at),slot:g.slot,delta:g.delta,held:g.weapon,sameSecondCandidates:candidates.length,
        matched:replayAt!==null,replayEventMs:replayAt===null?null:replayAt-g.at,
        receipts:w.filter(x=>x.stage==='receive').length,published:at===null?null:time(at),
        receiveMs:offset(w,'receive'),queuedMs:offset(a,'queued_sink'),widget:tally(w,'stage'),audio:tally(a,'stage')};
});
const coverage=rounds.filter(r=>r.end).map(r=>({
    start:time(r.start).slice(0,8),end:time(r.end).slice(0,8),kills:r.kills,plants:r.plants,
    covered:intervals.some(i=>i.first<=r.end && i.end>=r.end+999),
    results:events.filter(e=>e.kind.startsWith('round_') && e.at>=r.end && e.at<r.end+2000).length
}));
const report={run:id,recordings:intervals.map(i=>({frames:i.frames,start:time(i.first),end:time(i.end)})),rounds:coverage,events:tally(events,'kind'),cf,checks};
const escape=s=>String(s).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;');
const table=(headers,rows)=>'<table><tr>'+headers.map(x=>'<th>'+x+'</th>').join('')+'</tr>'+rows.map(row=>'<tr>'+row.map(x=>'<td>'+escape(x)+'</td>').join('')+'</tr>').join('')+'</table>';
const html='<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>R17 · CS2 本地机器人实测</title>'+
'<style>body{margin:3em auto;max-width:960px;padding:0 1em;font:16px/1.65 system-ui;color:#132e40}table{width:100%;border-collapse:collapse}td,th{padding:.5em;border-bottom:1px solid #ccd9df;text-align:left}th{background:#e7f4f2}pre{background:#f4f7fa;padding:1em;overflow:auto}</style>'+
'<h1>R17 · CS2 本地机器人实测</h1><p>Dust II / '+id+' · 服务器时间精度为秒，其他时间来自本机日志。全场击杀不等于当前视角应触发次数。</p>'+
table(['开始','结束','全场击杀','安包','结算秒 GSI 覆盖','服务结算事件'],coverage.map(r=>[r.start,r.end,r.kills,r.plants,r.covered?'完整':'不完整',r.results]))+
'<h2>CF 首帧</h2><p>按小组件事件独立统计。draw 表示绘制代码完成，不保证远程可见；expired 表示等到动画到期仍无有效首帧。取消、替换、记录不足不算到期。前台状态取最近 750 ms 内的采样，宿主窗口不等于小组件画布。</p>'+
table(['发布时间','事件','图层','接收','启动','绘制','到期未绘制','替换','游戏前台'],cf.map(c=>[c.at,c.kind,c.layer,c.received,c.started,c.drawn,c.expired,c.replaced,c.focus===null?'未知':c.focus?'是':'否']))+
'<h2>同一视角击杀数增加</h2><p>服务器候选按同秒、同阵营和手持武器筛选，非身份确认。服务按 ±250 ms、组件按发布时间、音频按发布后 250 ms 对照。时间差以毫秒计；入队不代表实际可听，动画启动不代表首帧绘制。</p>'+
table(['时间','手持','新增','服务器候选','服务匹配','组件接收 ms','音频入队 ms','CF 首帧记录'],checks.map(c=>[c.time,c.held,c.delta,c.sameSecondCandidates,c.matched?'是':'待核',c.receiveMs.join(', ')||'—',c.queuedMs.join(', ')||'—',Object.keys(c.widget).filter(s=>s.startsWith('cf_draw')).join(', ')||'未见']))+
'<h2>分段与事件明细</h2><pre>'+escape(JSON.stringify(report,null,2))+'</pre></html>';
fs.writeFileSync(path.join(dir,'report.html'),html);
console.log(JSON.stringify(report,null,2));
