// Executada no mundo isolado da aba. Não depende do estado do popup.
function capturePage(withText) {
  const clean = (v, n = 500) => (v || "").replace(/[\s\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]+/g, " ").trim().slice(0, n);
  function safe(value) {
    try {
      const u = new URL(value, location.href);
      if (!["http:", "https:"].includes(u.protocol) || u.username || u.password || u.port || u.pathname.includes("@")) return "";
      u.search = u.hash = "";
      return u.href.length <= 2048 ? u.href : "";
    } catch { return ""; }
  }
  const URLofPage = safe(location.href);
  if (!URLofPage) return null;
  if (withText) {
    const root = document.querySelector("article, main, [role=main]") || document.body;
    const nodes = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const parts = [];
    let length = 0, visited = 0;
    while (nodes.nextNode()) {
      if (++visited > 30000) throw Error("Página extensa");
      const e = nodes.currentNode.parentElement;
      if (!e || e.closest("script,style,template,noscript,form,button,input,select,textarea,[contenteditable],[hidden],[aria-hidden=true],[role=textbox]")) continue;
      if (!e.checkVisibility({opacityProperty:true,visibilityProperty:true}) || !e.getClientRects().length) continue;
      const part = clean(nodes.currentNode.nodeValue, 61441);
      if (part) {
        length += part.length + 1;
        if (length > 61440) throw Error("Texto extenso");
        parts.push(part);
      }
    }
    return {url:URLofPage, text:parts.join("\n")};
  }
  const metas = new Map();
  for (const m of document.querySelectorAll("meta[name],meta[property]")) {
    const k = (m.name || m.getAttribute("property")).toLowerCase();
    if (!k.startsWith("citation_") && !["og:title","dc.title","dc.creator","dc.identifier","dc.date","author"].includes(k)) continue;
    if (!metas.has(k)) metas.set(k, []);
    if (metas.get(k).length < 80 && m.content) metas.get(k).push(clean(m.content));
  }
  const get = (...keys) => keys.map(k => metas.get(k)?.[0]).find(Boolean);
  const doi = v => v?.match(/10\.\d{4,9}\/[-._;()/:a-z0-9]+/i)?.[0];
  const title = get("citation_title","dc.title","og:title") || clean(document.title) || URLofPage;
  const year = get("citation_publication_date","citation_date","dc.date")?.match(/\b(1\d{3}|20\d\d)\b/)?.[0];
  const authors = metas.get("citation_author") || metas.get("dc.creator") || metas.get("author");
  const page = {title, URL:URLofPage, type:get("citation_title") ? "article-journal" : "webpage",
    DOI:doi(get("citation_doi","dc.identifier")) || doi(URLofPage),
    author:authors?.filter(Boolean).map(literal=>({literal})),
    "container-title":get("citation_journal_title"), volume:get("citation_volume"), issue:get("citation_issue"),
    PMID:get("citation_pmid"), issued:year ? {"date-parts":[[Number(year)]]} : undefined};
  const rules = [
    [/^scholar\.google\.[a-z.]+$/, ".gs_rt a[href]"],
    [/(^|\.)sciencedirect\.com$/, "a.result-list-title-link,.result-item-content h2 a"],
    [/(^|\.)springer\.com$/, ".app-card-open__link,.c-card__title a,.title a"],
    [/(^|\.)ieee\.org$/, "xpl-results-item h3 a,.result-item-title a"],
    [/(^|\.)acm\.org$/, ".issue-item__title a,.title a[href*='/doi/']"],
    [/(^|\.)arxiv\.org$/, ".arxiv-result .list-title a[href*='/abs/'],dt a[title='Abstract']"],
    [/(^|\.)scielo\.(org|br)$/, ".item .title a,.item a[href*='/article/'],.results .title a"],
    [/^pubmed\.ncbi\.nlm\.nih\.gov$/, "a.docsum-title"]
  ];
  const selector = rules.find(([host])=>host.test(location.hostname))?.[1];
  const results = [], seen = new Set([URLofPage]);
  if (selector) for (const a of document.querySelectorAll(selector)) {
    const url = safe(a.href);
    const arxiv = a.closest(".arxiv-result")?.querySelector(".title") || a.closest("dt")?.nextElementSibling?.querySelector(".list-title");
    const name = clean((arxiv || a).innerText).replace(/^Title:\s*/i,"");
    if (!a.href || !url || seen.has(url) || !name) continue;
    seen.add(url);
    results.push({title:name,type:"article-journal",URL:url,DOI:doi(url),PMID:url.match(/^https:\/\/pubmed\.ncbi\.nlm\.nih\.gov\/(\d+)\//)?.[1]});
    if (results.length === 50) break;
  }
  return {page,results};
}
