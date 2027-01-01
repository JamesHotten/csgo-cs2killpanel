// Use the widget's publish timestamp, independently of GSI delta matching.
// In particular, two events inside the same GSI time window are not duplicates.
export function cfEvidence(widget, snapshots=[]) {
    const groups=new Map();
    for (const row of widget) {
        if(!['kill','assist'].includes(row.kind)) continue;
        const key=row.kind+':'+row.published_ms;
        if(!groups.has(key)) groups.set(key,[]);
        groups.get(key).push(row);
    }
    const out=[];
    for(const rows of groups.values()) {
        const at=rows[0].published_ms;
        const stages=label=>rows.filter(x=>x.stage===label);
        const nearest=snapshots.reduce((best,x)=>Math.abs(x.at-at)<Math.abs((best?.at??Infinity)-at)?x:best,null);
        const context=nearest && Math.abs(nearest.at-at)<=750 ? nearest:null;
        for(const layer of ['main','badge']) {
            const key=s=>'cf_'+s+'_'+layer;
            const starts=stages(key('start'));
            const results=['draw','expired','replaced','reset'].flatMap(s=>stages(key(s)).map(x=>({s,t:x.unix_ms})));
            if(!starts.length && !results.length)continue;
            const ambiguous=stages('receive').length!==1 || starts.length!==1 || results.length>1 ||
                results[0]?.t<starts[0]?.unix_ms;
            out.push({at,kind:rows[0].kind,layer,received:stages('receive').length,started:starts.length,
                drawn:stages(key('draw')).length,expired:stages(key('expired')).length,
                replaced:stages(key('replaced')).length,reset:stages(key('reset')).length,
                result:ambiguous?'ambiguous':results[0]?.s??'incomplete',
                elapsed:ambiguous||!results.length?null:results[0].t-starts[0].unix_ms,
                focus:context?.focused??null,windows:context?.windows??null});
        }
    }
    return out;
}

// Correlate mutually unique close timestamps before considering a wider window.
// Never pair by order alone: bursts can be replaced, batched or partly missing.
export function matchTimes(left,right,limits=[15,50,250]) {
    const matches=new Map(), used=new Set();
    for(const limit of limits) {
        const candidates=left.map((at,i)=>matches.has(i)?[]:
            right.flatMap((ts,j)=>!used.has(j)&&Math.abs(ts-at)<=limit?[j]:[]));
        const counts=new Map();
        for(const row of candidates) for(const j of row) counts.set(j,(counts.get(j)??0)+1);
        candidates.forEach((row,i)=>{
            if(row.length===1 && counts.get(row[0])===1) {
                matches.set(i,row[0]);
                used.add(row[0]);
            }
        });
    }
    return matches;
}
