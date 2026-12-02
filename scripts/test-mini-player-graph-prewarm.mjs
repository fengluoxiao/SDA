import assert from 'node:assert/strict';
import {build} from 'esbuild';
const compile=async file=>(await build({entryPoints:[file],bundle:true,platform:'node',format:'cjs',write:false,external:['*']})).outputFiles[0].text;
const load=(code,require)=>{const m={exports:{}};new Function('require','module','exports',code)(require,m,m.exports);return m.exports;};
const geometry=load(await compile('apps/mobile/src/mini-player-motion.ts'),()=>({}));
const contexts=new Map();let current,cursor=0,allocations=0;
const same=(a,b)=>a&&b&&a.length===b.length&&a.every((v,i)=>Object.is(v,b[i]));
const react={
 memo:fn=>fn,useEffect(){},
 useRef(value){const i=cursor++;return current[i]??(current[i]={current:value});},
 useMemo(fn,deps){const i=cursor++;if(!current[i]||!same(current[i].deps,deps))current[i]={deps,value:fn()};return current[i].value;},
 createElement:(type,props,...children)=>({type,props:{...props,children}}),
};
class Value {constructor(value){this.value=value;}interpolate(config){++allocations;return{value:this,config};}}
const native={Animated:{Value,View:'AnimatedView'},Image:'Image',Text:'Text',View:'View',StyleSheet:{absoluteFill:{position:'absolute',top:0,bottom:0,left:0,right:0},create:x=>x}};
const api=load(await compile('apps/mobile/src/SharedMiniPlayerTransition.tsx'),name=>{
 if(name==='react')return react;if(name==='react-native')return native;
 if(name==='./mini-player-motion')return geometry;
 if(name==='./ios-ui-model')return{formatPlaybackTime:ms=>String(Math.floor(ms/1000))};
 if(name==='./player-progress-paint')return{PLAYER_PROGRESS_PAINT:{trackColor:'#fff',trackAlpha:.24,fillColor:'#c9c9ce'}};
 if(name==='./IOSPlaybackSymbol')return{IOSPlaybackSymbol:'Symbol'};
 throw Error(name);
});
function renderNode(node,key){
 if(node==null||typeof node!=='object')return node;
 if(Array.isArray(node))return node.map((x,i)=>renderNode(x,key+':'+i));
 if(typeof node.type==='function'){
  current=contexts.get(key)??[];contexts.set(key,current);cursor=0;
  return renderNode(node.type(node.props),key+':body');
 }
 return{...node,props:{...node.props,children:renderNode(node.props.children,key+':children')}};
}
const frames={artwork:{x:0,y:0,width:390,height:390},progress:{x:450,y:220,width:280,height:5},time:{x:450,y:240,width:24,height:14},mini:{x:780,y:42,width:48,height:54}};
const travel=new Value(0);
let props={frames,value:travel,active:false,motionId:0,positionMs:10000,durationMs:200000,home:true,targetColor:'#fff',backgroundColor:'#303034'};
const render=()=>renderNode({type:api.SharedMiniPlayerTransition,props},'root');
let tree=render();assert.equal(tree.props.style.at(-1).opacity,0);assert.equal(tree.props.pointerEvents,'none');
assert(allocations>200,'the hidden idle tree must attach the segment graph before navigation');
let before=allocations;props={...props,active:true,motionId:1,home:false};tree=render();
assert.equal(tree.props.style.at(-1).opacity,1);assert.equal(allocations,before,'tab selection must allocate no interpolation graph');
props={...props,positionMs:13000};render();assert.equal(allocations,before,'playback ticks cannot rebuild a running graph');
props={...props,motionId:2,home:true};render();assert.equal(allocations,before,'native-position reversal reuses the attached graph');
props={...props,active:false,motionId:0};render();assert(allocations>before,'idle state refreshes the next transfer outside the gesture');
before=allocations;
for(let id=3;id<103;++id){props={...props,active:true,motionId:id,home:id%2===0};render();props={...props,active:false,motionId:0};render();}
assert.equal(allocations,before,'100 repeated transfers retain their segment/interpolation identities');
console.log('PASS mini-player graph: prepared while hidden; zero interpolation allocations on navigation, playback ticks and reversal; stable across 100 transfers.');
