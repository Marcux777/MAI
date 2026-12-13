/** @OnlyCurrentDoc */
function onOpen() {
  DocumentApp.getUi().createMenu("MAI")
    .addItem("Inserir marcador", "insertMai")
    .addItem("Listar chaves", "listMai")
    .addItem("Atualizar", "updateMai")
    .addItem("Finalizar cópia", "finishMai").addToUi();
}

function validMai_(group) {
  const keys = group.split(",");
  return group === "bib" || (keys.length <= 50 && new Set(keys).size === keys.length &&
    keys.every(k => k !== "bib" && /^[a-zA-Z0-9:_-]{1,200}$/.test(k)));
}

function insertMai() {
  const ui = DocumentApp.getUi();
  const result = ui.prompt("Chaves separadas por vírgula ou bib para a bibliografia",ui.ButtonSet.OK_CANCEL);
  if (result.getSelectedButton() !== ui.Button.OK) return;
  const group = result.getResponseText().trim();
  const cursor = DocumentApp.getActiveDocument().getCursor();
  if (!validMai_(group) || !cursor || !cursor.insertText("[[mai:" + group + "]]"))
    ui.alert("Confira as chaves e coloque o cursor no corpo do texto.");
}

function scanMai_(nodes) {
  const fields = [];
  for (const node of nodes) {
    const source = node.getText();
    let start = 0;
    while ((start = source.indexOf("[[mai:", start)) !== -1) {
      const end = source.indexOf("]]",start + 6);
      const raw = source.slice(start+6,end);
      const [key, ...old] = raw.split("|");
      if (end < 0 || raw.includes("[[") || /[\r\n]/.test(raw) || old.length > 1 ||
          !validMai_(key) || fields.length > 200 || fields.some(f=>f.key === "bib"))
        throw Error("Confira os marcadores e deixe a bibliografia por último.");
      fields.push({node,start,end:end+1,key});
      start = end+2;
    }
  }
  if (fields.length < 2 || fields[fields.length-1].key !== "bib")
    throw Error("Inclua citações e um marcador [[mai:bib]] ao final.");
  return fields;
}

function fieldsMai_() {
  const body = DocumentApp.getActiveDocument().getActiveTab().asDocumentTab().getBody();
  const nodes = [];
  for (let i=0;i<body.getNumChildren();i++) {
    const p=body.getChild(i);
    if (![DocumentApp.ElementType.PARAGRAPH,DocumentApp.ElementType.LIST_ITEM].includes(p.getType())) continue;
    for (let j=0;j<p.getNumChildren();j++) {
      const child=p.getChild(j);
      if (child.getType()===DocumentApp.ElementType.TEXT) nodes.push(child.asText());
    }
  }
  const fields=scanMai_(nodes);
  if ((body.getText().match(/\[\[mai:/g)||[]).length!==fields.length)
    throw Error("Mova os marcadores para parágrafos simples.");
  return fields;
}

function applyMai_(fields, response, finish) {
  const lines = response.replace(/\r\n/g,"\n").replace(/\n$/,"").split("\n");
  if (lines.shift() !== "MAI1" || lines.length !== fields.length || response.length>262145)
    throw Error("Resposta MAI incompleta ou extensa.");
  const values = fields.map(({key},i)=>{
    const [group,value,...extra]=lines[i].split("|");
    if (group!==key || !value || !value.trim() || extra.length || /\[\[|\]\]|[\u0000-\u001f\u007f-\u009f]/.test(value) ||
        (key!=="bib" && value.includes("¶"))) throw Error("Resposta incompatível com o documento.");
    return finish ? value.replace(/¶/g,"\n") : "[[mai:"+key+"|"+value+" ]]";
  });
  for (let i=fields.length-1;i>=0;i--) {
    const {node,start,end}=fields[i];
    node.insertText(start,values[i]);
    node.deleteText(start+values[i].length,end+values[i].length);
  }
}

function listMai() {
  const t=HtmlService.createTemplate('<textarea readonly style="width:100%;height:95%"><?= keys ?></textarea>');
  t.keys=fieldsMai_().slice(0,-1).map(f=>f.key).join("\n");
  DocumentApp.getUi().showModalDialog(t.evaluate(),"Copie as chaves para mai-cite");
}
function updateMai(){ dialogMai_(false); }
function finishMai(){ dialogMai_(true); }
function dialogMai_(finish) {
  const t=HtmlService.createTemplateFromFile("Response");
  t.finish=finish;
  DocumentApp.getUi().showModalDialog(t.evaluate(),finish?"Finalizar só em uma cópia":"Atualizar com mai-cite");
}
function submitMai(response,finish) {
  if(typeof response !== "string" || typeof finish !== "boolean") throw Error("Entrada inválida.");
  const lock=LockService.getDocumentLock();
  lock.waitLock(5000);
  try {applyMai_(fieldsMai_(),response,finish);}
  finally {lock.releaseLock();}
}
