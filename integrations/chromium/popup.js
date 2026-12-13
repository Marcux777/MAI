"use strict";
const byId = id => document.getElementById(id);
const [list, extras, copy, preview, pdf, rights, consent, notice, save] =
  ["list","extras","copy","preview","pdf","rights","consent","notice","save"].map(byId);
const encoder = new TextEncoder();
const checks = [];
let tabId, docId, page, abstract, loading = false;

function selected() {
  return checks.filter(([input]) => input.checked).map(([, item]) => item);
}

function update() {
  const items = selected();
  extras.disabled = items.length !== 1 || items[0] !== page;
  if (extras.disabled) {
    copy.checked = consent.checked = byId("include").checked = false;
    preview.value = pdf.value = "";
    preview.hidden = true;
  }
  rights.hidden = !pdf.files.length;
  save.disabled = loading || !items.length || items.length > 50 || (!rights.hidden && !consent.checked);
  notice.textContent = items.length > 50 ? "Selecione até 50 referências." : "";
  save.textContent = "Salvar pacote .maiweb · " + items.length;
}

function row(item, isPage) {
  const label = document.createElement("label");
  const input = document.createElement("input");
  input.type = "checkbox";
  input.checked = isPage;
  const detail = document.createElement("small");
  detail.textContent = [item.URL, item.DOI, item.PMID].filter(Boolean).join(" · ");
  label.append(input, (isPage ? " Aba atual · " : " ") + item.title, detail);
  list.append(label);
  checks.push([input, item]);
  input.addEventListener("change", update);
}

async function inspect() {
  const [tab] = await chrome.tabs.query({active:true, currentWindow:true});
  tabId = tab.id;
  const [result] = await chrome.scripting.executeScript({
    target:{tabId}, func:capturePage, args:[false]
  });
  docId = result.documentId;
  page = result.result.page;
  abstract = result.result.abstract;
  if(abstract){
    byId("summary").hidden=false;
    byId("abstract").textContent=abstract+(result.result.truncated?" … (resumo cortado em 12 KiB)":"");
  }
  row(page, true);
  result.result.results.forEach(item=>row(item,false));
  update();
}

pdf.onchange = () => { consent.checked = false; update(); };
consent.onchange = update;
copy.onchange = async () => {
  preview.hidden = true;
  preview.value = "";
  if (!copy.checked) return;
  loading = true;
  update();
  let failure = false;
  try {
    const [response] = await chrome.scripting.executeScript({
      target:{tabId,documentIds:[docId]}, func:capturePage, args:[true]
    });
    const result = response.result;
    if (result.url !== page.URL || !result.text || encoder.encode(result.text).length > 61440) throw Error();
    if (copy.checked && !extras.disabled) {
      preview.value = result.text;
      preview.hidden = false;
    }
  } catch {
    copy.checked = false;
    failure = true;
  } finally {
    loading = false;
    update();
    if (failure) notice.textContent = "Texto ausente, acima de 60 KiB ou aba alterada. Nenhuma cópia incluída.";
  }
};

save.onclick = async () => {
  if (save.disabled) return;
  const items = selected(), file = pdf.files[0];
  const text = copy.checked ? preview.value : "";
  if (encoder.encode(text).length > 61440 || (copy.checked && !text.trim())) {
    notice.textContent = "Confira o texto. O limite é de 60 KiB.";
    return;
  }
  if ((file || text) && (items.length !== 1 || items[0] !== page)) return;
  if (byId("include").checked && items.length===1 && items[0]===page) items[0]={...page,abstract};
  const json = JSON.stringify({version:1, items, text, pdf_bytes:file?.size || 0}, (_,v)=>v ?? undefined);
  if (encoder.encode(json).length > 1048576) {
    notice.textContent = "Metadados acima de 1 MiB. Selecione menos itens.";
    return;
  }
  try {
    if (file && (!consent.checked || file.size > 12582912 || await file.slice(0,5).text() !== "%PDF-")) {
      notice.textContent = "Confirme um PDF válido de até 12 MiB.";
      return;
    }
    const data = new Blob(file ? [json,"\n",file] : [json,"\n"],{type:"application/octet-stream"});
    const link = document.createElement("a");
    link.href = URL.createObjectURL(data);
    link.download = "referencias.maiweb";
    link.click();
    setTimeout(()=>URL.revokeObjectURL(link.href), 30000);
    notice.textContent = "Confira o download e importe o pacote na MAI.";
  } catch { notice.textContent = "Falha ao criar o pacote. Confira o arquivo escolhido."; }
};
inspect().catch(()=>{notice.textContent="Abra uma página HTTP ou HTTPS compatível e tente novamente.";});
