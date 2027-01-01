import assert from 'node:assert/strict';
import {test} from 'node:test';
import {cfEvidence,matchTimes} from '../../Tools/GSI/cf-evidence.mjs';

function trace(at,stages,kind='kill'){
    return stages.map((stage,i)=>({kind,stage,unix_ms:at+i,published_ms:at}));
}
test('107 ms double headshot: do not merge or reuse an event',()=>{
    assert.deepEqual([...matchTimes([67,174],[69,176])],[[0,0],[1,1]]);
    assert.equal(matchTimes([100,102],[101]).size,0);
    assert.equal(matchTimes([100],[100,100]).size,0);
    assert.equal(matchTimes([100],[351]).size,0);
});
test('two receivers are not two service kills or two visible frames',()=>{
    const copy=trace(100,['receive','dispatch','cf_start_main','cf_expired_main']);
    const rows=cfEvidence([...copy,...copy]);
    assert.equal(rows.length,1);
    assert.equal(rows[0].received,2);
    assert.equal(rows[0].expired,2);
    assert.equal(rows[0].drawn,0);
    assert.equal(rows[0].elapsed,null);
});
test('main, badge and assist are independent; stale host sample is ignored',()=>{
    const rows=cfEvidence([
        ...trace(50,['receive','cf_start_main','cf_start_badge','cf_draw_main','cf_expired_badge']),
        ...trace(50,['receive','cf_start_badge','cf_reset_badge'],'assist'),
        ...trace(1000,['receive','cf_start_main','cf_replaced_main']),
        ...trace(2000,['receive','cf_start_main'])
    ],[{at:55,focused:true,windows:[]}]);
    assert.deepEqual(rows.map(x=>x.result),['draw','expired','reset','replaced','incomplete']);
    assert.deepEqual(rows.map(x=>x.focus),[true,true,true,null,null]);
});
