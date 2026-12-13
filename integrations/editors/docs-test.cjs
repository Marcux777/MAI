const fs = require("node:fs");
const vm = require("node:vm");
const assert = require("node:assert/strict");
const api = vm.createContext({});
vm.runInContext(fs.readFileSync(__dirname + "/docs/Code.gs","utf8"), api);
function node(text) {
  return {
    getText:()=>text,
    insertText(i,value){text=text.slice(0,i)+value+text.slice(i);},
    deleteText(i,j){text=text.slice(0,i)+text.slice(j+1);}
  };
}
const draft="Antes [[mai:b]] e [[mai:a,b]]. Depois [[mai:b]].\n[[mai:bib]]";
const ieee="MAI1\nb|[1]\na,b|[1], [2]\nb|[1]\nbib|[1] B¶[2] A";
let doc = node(draft);
const apply=(value,final=false)=>api.applyMai_(api.scanMai_([doc]),value,final);
for(const invalid of [ieee.replace("a,b","b,a"),ieee.slice(0,20),ieee+"|x",ieee+"[[mai:bad]]"]){
  assert.throws(()=>apply(invalid));
  assert.equal(doc.getText(),draft);
}
apply(ieee);
doc=node(doc.getText());
assert.match(doc.getText(),/b\|\[1\] /);
const apa="MAI1\nb|(B, 2023)\na,b|(A, 2022; B, 2023)\nb|(B, 2023)\nbib|A. 2022.¶B. 2023.";
apply(apa);
doc=node(doc.getText().replace("mai:a,b","mai:a"));
assert.throws(()=>apply(apa));
apply(apa.replace("a,b|(A, 2022; B, 2023)","a|(A, 2022)"),true);
assert.equal(doc.getText(),"Antes (B, 2023) e (A, 2022). Depois (B, 2023).\nA. 2022.\nB. 2023.");
for(const broken of ["[[mai:a","[[mai:a]][[mai:bib]][[mai:bib]]","[[mai:a|[[mai:b]]]][[mai:bib]]"])
  assert.throws(()=>api.scanMai_([node(broken)]));
console.log("PASS marcadores, reabertura simulada, edição, estilo, recusa sem efeito e cópia final");
assert.equal(api.scanMai_([node("[[mai:a]]".repeat(200)+"[[mai:bib]]")]).length,201);
assert.throws(()=>api.scanMai_([node("[[mai:a]]".repeat(201)+"[[mai:bib]]")]));
