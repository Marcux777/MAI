import {unlock} from "./local.js";
const $ = id=>document.getElementById(id);
const bytes = text=>new TextEncoder().encode(text).length;
let session, busy=false;
const fresh=()=>crypto.randomUUID();
function say(message){$("status").textContent=message;$("status").className=message==="Sincronização concluída."?"ok":"";}
function failure(code){
  return ({401:"Acesso recusado ou revogado. As cópias e pendências locais foram preservadas.",
    403:"Sem permissão para esta operação.",422:"Confira os metadados, o texto e os limites do anexo.",
    507:"O grupo atingiu o limite de armazenamento."})[code] || "Não foi possível sincronizar. Confira a conexão e tente novamente.";
}
async function run(fn){
  if(busy)return;
  busy=true;
  $("library").inert=true;
  $("gate").inert=true;
  $("reader").inert=true;
  try{await fn();}
  catch(e){
    const message=e.name==="QuotaExceededError"?"Espaço insuficiente. A alteração não foi gravada.":e.user||"Falha ao processar dados. Confira a entrada e o armazenamento local.";
    if($("reader").open)$("problem").textContent=message;
    else say(message);
  }finally{
    busy=false;
    for(const id of ["gate","library","reader"])$(id).inert=false;
    if(session)render();
  }
}
function bad(user){return Object.assign(Error(user),{user});}
async function request(token,action,body=""){
  let response;
  try{
    response=await fetch("/sync/"+action,{method:"POST",body,headers:{Authorization:"Bearer "+token},
      cache:"no-store",credentials:"omit",redirect:"error",signal:AbortSignal.timeout(30000)});
  }catch{throw bad(failure(0));}
  if(!response.ok)throw Object.assign(bad(failure(response.status)),{status:response.status});
  return response.json();
}
async function enter(){
  const token=$("secret").value.trim();
  $("secret").value="";
  if(!/^[0-9a-f-]{36}\.[0-9a-f]{64}$/.test(token))throw bad("Confira a credencial.");
  const db=await unlock(token);
  try{
    let grant=await db.get("grant");
    if(!grant){
      const {group,edit}=await request(token,"list");
      grant={group,edit};
      await db.write([["grant",grant]]);
    }
    const index=await db.get("index")||{};
    session={token,db,index,...grant};
  }catch(e){db.close();throw e;}
  $("gate").hidden=true;
  $("library").hidden=false;
  $("add").hidden=!session.edit;
  $("group").textContent=session.group+(session.edit?" · edição":" · leitura");
  render();
  await sync();
}
function el(tag,text,parent){
  const node=document.createElement(tag);
  node.textContent=text;
  parent.append(node);
  return node;
}
function action(parent,label,fn){
  const b=el("button",label,parent);
  b.onclick=()=>run(fn);
  return b;
}
const qty=(n,word)=>n+" "+word+(n===1?"":"s");
function render(){
  const list=$("list"),term=$("query").value.trim().toLowerCase();
  list.replaceChildren();
  const all=Object.values(session.index);
  $("count").textContent=[qty(all.length,"referência"),qty(all.filter(v=>v.pending).length,"pendente"),qty(all.filter(v=>v.conflict).length,"conflito")].join(" · ");
  for(const row of all){
    if(!(row.title+" "+row.doi).toLowerCase().includes(term))continue;
    const b=action(list,row.title,()=>openRecord(row.id));
    el("small",row.conflict?"Conflito · revisar":row.pending?"Pendente":row.doi||"Disponível offline",b);
  }
}
async function commit(...records){
  const index={...session.index};
  const entries=[];
  for(const r of records){
    const d=r.doc;
    index[d.id]={id:d.id,title:d.item.title,doi:d.item.DOI||"",rev:d.rev,pending:r.pending,conflict:!!r.remote};
    entries.push([d.id,r]);
  }
  await session.db.write([...entries,["index",index]]);
  session.index=index;
}
async function sync(){
  if(!navigator.onLine){say("Sem rede. As alterações salvas ficam neste dispositivo.");return;}
  say("Sincronizando…");
  const {token,db,index}=session;
  const {items,group,edit}=await request(token,"list");
  if(group!==session.group||edit!==session.edit)throw bad("A concessão mudou. Confira o acesso.");
  let failures=0;
  for(const row of Object.values(index)){
    if(!row.pending || row.conflict)continue;
    const {doc}=await db.get(row.id);
    try{
      const {rev}=await request(token,"save",JSON.stringify(doc));
      await commit({doc:{...doc,rev},pending:false});
      items[row.id]=rev;
    }catch(e){
      if(e.status===409){
        const remote=await request(token,"read",doc.id);
        await commit({doc,pending:true,remote});
      }else if([422,507,413].includes(e.status)){failures++;say(e.user);}
      else throw e;
    }
  }
  for(const [id,rev] of Object.entries(items)){
    const local=session.index[id];
    if(local?.pending || local?.rev===rev)continue;
    const doc=await request(token,"read",id);
    await commit({doc,pending:false});
  }
  if(!failures)say(Object.values(session.index).some(r=>r.conflict)?"Resolva os conflitos indicados na lista.":"Sincronização concluída.");
}
async function stage(doc){
  const next={...doc,mutation:fresh()};
  if(bytes(next.text)>61440||bytes(JSON.stringify(next.item))>65536||bytes(JSON.stringify(next))>18*1024*1024)
    throw bad("Confira o limite do texto (60 KiB), da ficha (64 KiB) e do registro (18 MiB).");
  await commit({doc:next,pending:true});
}
async function pdfData(file){
  if(!file)return "";
  if(file.size>12582912||await file.slice(0,5).text()!=="%PDF-")throw bad("Escolha um PDF de até 12 MiB.");
  const data=new Uint8Array(await file.arrayBuffer());
  let binary="";
  for(let i=0;i<data.length;i+=16384)binary+=String.fromCharCode(...data.subarray(i,i+16384));
  return btoa(binary);
}
function binary(pdf){return Uint8Array.from(atob(pdf),c=>c.charCodeAt(0));}
async function create(){
  const title=$("title").value.trim(),url=$("url").value.trim();
  if(!title)throw bad("Informe o título.");
  const item={type:"webpage",title};
  if(url){
    const parsed=URL.parse(url);
    if(!parsed || !/^https?:$/.test(parsed.protocol)||parsed.port||!parsed.hostname.includes(".")||/[?#@]/.test(url))throw bad("Use uma URL HTTP(S) pública sem parâmetros ou credenciais.");
    item.URL=parsed.href;
  }
  if(!confirm("Compartilhar esta referência, texto e arquivo com todo o grupo?"))return;
  await stage({id:fresh(),rev:0,item,text:$("text").value,notes:[],pdf:await pdfData($("file").files[0])});
  for(const id of ["title","url","text","file"])$(id).value="";
  $("add").open=false;
  await sync();
}
async function importFile(){
  const file=$("bundle").files[0];
  if(!file||file.size>16777216)throw bad("Selecione um arquivo de até 16 MiB.");
  let items,text="",pdf="",notes=[];
  if(file.name.endsWith(".maiweb")){
    const prefix=new Uint8Array(await file.slice(0,4194305).arrayBuffer());
    const end=prefix.indexOf(10);
    if(end<0)throw bad("Cabeçalho de captura inválido.");
    const head=JSON.parse(new TextDecoder("utf-8",{fatal:true}).decode(prefix.slice(0,end)));
    if(head.version!==1||head.items.length!==1||head.pdf_bytes!==file.size-end-1)throw bad("Selecione uma captura de uma só obra.");
    items=head.items;text=head.text??"";
    if(head.group_export===true)notes=head.notes??[];
    if(!Array.isArray(notes)||notes.length>500||notes.some(n=>!Number.isInteger(n?.page)||n.page<1||n.page>5000||typeof n.body!=="string"||!n.body.trim()||bytes(n.body)>4096))throw bad("Notas de grupo inválidas.");
    if(head.pdf_bytes)pdf=await pdfData(file.slice(end+1));
  }else items=JSON.parse(await file.text());
  if(typeof text!=="string"||!Array.isArray(items)||!items.length||items.length>50||
    items.some(i=>typeof i?.title!=="string"||!i.title.trim()||typeof i.type!=="string"||bytes(JSON.stringify(i))>65536))
    throw bad("Confira as referências CSL. Use de 1 a 50 itens.");
  if(!confirm("Compartilhar "+items.length+" referência(s) e todos os campos, texto e PDF incluídos? Confira a origem.\n"+items.map(i=>i.title.slice(0,80)).join("\n")))return;
  if(bytes(text)>61440)throw bad("O texto excede 60 KiB.");
  await commit(...items.map(item=>({doc:{id:fresh(),rev:0,mutation:fresh(),item,text,pdf,notes},pending:true})));
  $("bundle").value="";
  $("add").open=false;
  await sync();
}
function download(blob,name){
  const a=document.createElement("a");
  a.href=URL.createObjectURL(blob);
  a.download=name;
  a.click();
  setTimeout(()=>URL.revokeObjectURL(a.href),30000);
}
function exportRecord(d){
  const pdf=binary(d.pdf);
  const header=JSON.stringify({version:1,group_export:true,items:[d.item],text:d.text,notes:d.notes,pdf_bytes:pdf.length});
  if(bytes(header)>4194304||bytes(header)+1+pdf.length>16777216)throw bad("Pacote acima de 16 MiB.");
  download(new Blob([header,"\n",pdf],{type:"application/octet-stream"}),"referencia.maiweb");
}
function showDoc(parent,doc){
  el("h2",doc.item.title,parent);
  el("p",[doc.item.DOI,doc.item.URL].filter(Boolean).join(" · "),parent);
  if(doc.pdf)action(parent,"Baixar PDF",()=>download(new Blob([binary(doc.pdf)],{type:"application/pdf"}),"leitura.pdf"));
  el("pre",doc.text||doc.item.abstract||"",parent);
  for(const n of doc.notes)el("p","Página "+n.page+" · "+n.body,parent);
  action(parent,"Exportar para a MAI",()=>exportRecord(doc)).className="light";
}
async function openRecord(id){
  const {doc,remote,pending}=await session.db.get(id);
  const box=$("content");
  box.replaceChildren();
  const problem=el("p","",box);
  problem.id="problem";problem.className="alert";
  if(remote)el("h2","Sua versão pendente",box);
  showDoc(box,doc);
  if(remote){
    el("h2","Versão do grupo",box);
    showDoc(box,remote);
    for(const keep of [true,false])action(box,keep?"Preservar ambas":"Descartar minha versão",async()=>{
      if(!keep&&!confirm("Descartar as mudanças locais e usar a versão do grupo?"))return;
      const records=[{doc:remote,pending:false}];
      if(keep)records.push({doc:{...doc,id:fresh(),rev:0,mutation:fresh()},pending:true});
      await commit(...records);
      $("reader").close();
      await sync();
    });
  }else if(session.edit){
    const page=el("input","",el("label","Página",box));
    page.type="number";page.min=1;page.max=5000;page.value="1";
    const body=el("textarea","",el("label","Nota compartilhada",box));
    body.rows=3;
    action(box,"Adicionar nota",async()=>{
      const n=Number(page.value);
      if(!Number.isInteger(n)||n<1||n>5000||!body.value.trim()||bytes(body.value)>4096||doc.notes.length>=500)
        throw bad("Confira a página (1 a 5000) e a nota (até 4 KiB, máximo 500 notas).");
      await stage({...doc,notes:[...doc.notes,{page:n,body:body.value.trim()}]});
      $("reader").close();await sync();
    });
    if(pending)action(box,"Remover pendência local",async()=>{
      if(!confirm("Descartar a pendência e buscar novamente a cópia do grupo na próxima sincronização?"))return;
      const index={...session.index};delete index[id];
      await session.db.write([[id,null],["index",index]]);
      session.index=index;$("reader").close();await sync();
    }).className="light";
  }
  $("reader").showModal();
}
$("login").onclick=()=>run(enter);
$("sync").onclick=()=>run(sync);
$("create").onclick=()=>run(create);
$("import").onclick=()=>run(importFile);
$("close").onclick=()=>$("reader").close();
$("query").oninput=render;
$("logout").onclick=()=>{session.db.close();session=null;location.reload();};
$("clear").onclick=()=>run(async()=>{
  if(!confirm("Apagar todos os dados locais desta credencial, inclusive pendências? O grupo e os downloads permanecem."))return;
  await session.db.erase();$("logout").click();
});
window.addEventListener("online",()=>{if(session&&!$("reader").open)run(sync);});
window.addEventListener("offline",()=>say("Sem conexão. As pendências ficam no dispositivo."));
navigator.serviceWorker.register("/sw.js").catch(()=>say("Não foi possível preparar a reabertura offline."));
