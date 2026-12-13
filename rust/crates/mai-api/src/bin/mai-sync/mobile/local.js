// A chave de acesso não vai para o IndexedDB. Cada gravação inclui o estado da fila.
const encode = s => new TextEncoder().encode(s);
async function digest(domain,secret) {
  return crypto.subtle.digest("SHA-256",encode(domain+"\n"+location.origin+"\n"+secret));
}
export async function unlock(secret) {
  const dbName = "mai-"+Array.from(new Uint8Array(await digest("mai/namespace",secret)),n=>n.toString(16).padStart(2,"0")).join("");
  const key = await crypto.subtle.importKey("raw",await digest("mai/offline/v1",secret),"AES-GCM",false,["encrypt","decrypt"]);
  let release;
  await new Promise((resolve,reject)=>{
    navigator.locks.request(dbName,{ifAvailable:true},lock=>{
      if(!lock){reject(Error("Feche a outra aba desta biblioteca."));return;}
      return new Promise(done=>{release=done;resolve();});
    }).catch(reject);
  });
  const db = await new Promise((resolve,reject)=>{
    const r=indexedDB.open(dbName,1);
    r.onupgradeneeded=()=>r.result.createObjectStore("data");
    r.onsuccess=()=>resolve(r.result);
    r.onerror=()=>{release();reject(r.error);};
  });
  async function seal(id,value){
    const iv=crypto.getRandomValues(new Uint8Array(12));
    const data=await crypto.subtle.encrypt({name:"AES-GCM",iv,additionalData:encode(id)},key,encode(JSON.stringify(value)));
    return {iv,data};
  }
  async function get(id){
    const value=await new Promise((resolve,reject)=>{
      const r=db.transaction("data").objectStore("data").get(id);
      r.onsuccess=()=>resolve(r.result);
      r.onerror=()=>reject(r.error);
    });
    if (!value) return null;
    const data=await crypto.subtle.decrypt({name:"AES-GCM",iv:value.iv,additionalData:encode(id)},key,value.data);
    return JSON.parse(new TextDecoder().decode(data));
  }
  async function write(entries){
    const sealed=await Promise.all(entries.map(async ([id,value])=>[id,await seal(id,value)]));
    await new Promise((resolve,reject)=>{
      const tx=db.transaction("data","readwrite");
      tx.oncomplete=()=>resolve();
      tx.onabort=()=>reject(tx.error);
      try{for(const [id,value] of sealed)tx.objectStore("data").put(value,id);}
      catch(e){tx.abort();reject(e);}
    });
  }
  function close(){db.close();release();}
  function erase(){
    return new Promise((resolve,reject)=>{
      const tx=db.transaction("data","readwrite");
      tx.objectStore("data").clear();
      tx.oncomplete=()=>resolve();
      tx.onabort=()=>reject(tx.error);
    });
  }
  return {get,write,close,erase};
}
