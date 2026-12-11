/* ============================================================================
   Trimtab V1.8.1 — Onboarding du premier lancement, Licence & confiance,
   rapports automatiques. Module ES autonome branché sur window.trimtab
   (exposé par app.js) et sur les événements trimtab:ready / trimtab:view.
   ============================================================================ */

const $ = id => document.getElementById(id);
const esc = s => String(s ?? "").replace(/[&<>"']/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

const ICON = {
  lock: '<svg class="lock-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="4" y="11" width="16" height="10" rx="2.5"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/></svg>',
  shield: '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3l8 3v6c0 4.5-3.4 8.3-8 9-4.6-.7-8-4.5-8-9V6z"/><path d="M9 12l2 2 4-4"/></svg>',
  bug: '<svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="7" y="7" width="10" height="13" rx="5"/><path d="M9 7a3 3 0 0 1 6 0M4 13h3M17 13h3M5 8l2 2M19 8l-2 2M5 19l2-2M19 19l-2-2"/></svg>',
  audit: '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4.2-4.2"/></svg>',
  check: '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 6L9 17l-5-5"/></svg>',
  doc: '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5M9 13h6M9 17h4"/></svg>',
  mark: '<svg viewBox="0 0 24 24" width="26" height="26" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v18"/><path d="M12 7l6 5-6 5"/><path d="M6 10v4"/></svg>'
};

const SOURCE_LABEL = {
  core: "Module cœur",
  edition_mandatory: "Obligatoire (édition personnelle)",
  edition_default: "Valeur par défaut de l'édition",
  admin_override: "Choix d'un administrateur",
  not_entitled: "Non inclus dans la licence"
};

const STATUS_BADGE = {
  verified: ["accent", "À publier"],
  published: ["ok", "Publié"],
  duplicate: ["", "Doublon"],
  rejected: ["warn", "Refusé"]
};

const xp = { overview: null, reports: [], onbStep: 0 };

function app() {
  return window.trimtab;
}

async function loadOverview() {
  xp.overview = await app().api("/v1/system/licence");
  renderEditionChip();
  return xp.overview;
}

function isReportingOn(ov = xp.overview) {
  return Boolean(ov?.flags?.find(f => f.key === "self_report.bugs")?.enabled);
}

/* ------------------------------------------------------------ Puce d'édition */
function renderEditionChip() {
  const chip = $("editionChip");
  const ov = xp.overview;
  if (!chip || !ov) return;
  const commercial = ov.edition === "commercial";
  chip.hidden = false;
  chip.className = `edition-chip${commercial ? " commercial" : ""}`;
  chip.innerHTML = `${ICON.shield}<span>${commercial ? "Commerciale" : "Personnelle"}</span>`;
  chip.title = `${ov.edition_label} — licence ${ov.license.verification === "signed" ? "signée" : "déclarée"}`;
}

/* --------------------------------------------------------------- Onboarding */
function onboardingSteps(ov) {
  const personal = ov.edition === "personal";
  const reportingOn = isReportingOn(ov);
  const isHuman = ov.viewer.role === "human";
  const repo = esc(ov.reporting.repository);

  const reportingCard = personal
    ? `<div class="onb-card mandatory">
         <h4>${ICON.lock} Condition de l'usage personnel gratuit</h4>
         <p>Quand l'agent qui utilise Trimtab détecte un bug <strong>dans Trimtab lui-même</strong>, il en fait un rapport automatique publié sur le dépôt public <a href="https://github.com/${repo}" target="_blank" rel="noopener">${repo}</a>. Cette option ne peut pas être désactivée dans l'édition personnelle.</p>
       </div>`
    : `<div class="onb-card">
         <h4>${ICON.shield} Édition commerciale : vous décidez</h4>
         <p>Le rapport automatique est <strong>${reportingOn ? "activé" : "désactivé par défaut"}</strong>. Les membres du groupe <code>${esc(ov.viewer.admin_group)}</code> peuvent l'activer à tout moment depuis <em>Licence &amp; confiance</em>.</p>
       </div>`;

  const accept = personal
    ? `<label class="onb-accept" for="onbAcceptBox">
         <input type="checkbox" id="onbAcceptBox">
         <span>J'ai compris que le rapport automatique des bugs de Trimtab est <strong>obligatoire</strong> pour l'usage personnel gratuit, et que les failles de sécurité sont signalées <strong>en privé</strong>.</span>
       </label>`
    : "";

  return [
    `<div class="onb-mark">${ICON.mark}</div>
     <div class="onb-eyebrow">Bienvenue • Trimtab ${esc(ov.version)}</div>
     <h2 class="onb-title" id="onbTitle">Le poste de pilotage <span class="grad">déterministe</span> de vos agents.</h2>
     <p class="onb-lead">Protocoles, preuves, graphe de code et validations humaines au même endroit. Avant de commencer, deux minutes pour vous présenter votre édition et notre engagement qualité.</p>`,

    `<div class="onb-eyebrow">Votre édition</div>
     <h2 class="onb-title">${personal ? "Personnelle, <span class=\"grad\">gratuite</span>." : "Commerciale, <span class=\"grad\">sous licence</span>."}</h2>
     <p class="onb-lead">${personal
        ? "Trimtab est gratuit pour un usage personnel et non commercial (PolyForm Noncommercial 1.0.0). En échange, votre agent aide à fiabiliser Trimtab pour tout le monde."
        : `Licence commerciale${ov.license.licensee ? ` au nom de <strong>${esc(ov.license.licensee)}</strong>` : ""}. Les options de partage restent sous le contrôle de vos administrateurs.`}</p>
     ${reportingCard}`,

    `<div class="onb-eyebrow">Rapport automatique</div>
     <h2 class="onb-title">Un bug détecté, <span class="grad">un rapport irréprochable</span>.</h2>
     <p class="onb-lead">Rien ne part sans passer par trois contrôles, puis l'agent publie avec sa propre identité GitHub. Trimtab ne détient aucun jeton.</p>
     <div class="pillars">
       <div class="pillar"><div class="pillar-ico">${ICON.audit}</div><h4>Audité</h4><p>Secrets, jetons et clés masqués automatiquement, champs bornés.</p></div>
       <div class="pillar"><div class="pillar-ico">${ICON.check}</div><h4>Vérifié</h4><p>Reproduction exigée, version en service contrôlée, doublons écartés.</p></div>
       <div class="pillar"><div class="pillar-ico">${ICON.doc}</div><h4>Documenté</h4><p>Issue structurée sur <a href="https://github.com/${repo}/issues" target="_blank" rel="noopener">${repo}</a>.</p></div>
     </div>
     <div class="onb-card">
       <h4>${ICON.shield} Faille de sécurité</h4>
       <p>Une vulnérabilité de Trimtab n'est <strong>jamais</strong> publiée en issue publique : elle est signalée en privé (GitHub Security Advisory), selon la <a href="${esc(ov.reporting.security_policy_url)}" target="_blank" rel="noopener">politique de sécurité</a>.</p>
     </div>`,

    `<div class="onb-eyebrow">Prêt</div>
     <h2 class="onb-title">Tout est <span class="grad">en place</span>.</h2>
     <p class="onb-lead">Vous retrouverez l'édition, les options et l'historique des rapports dans <strong>Licence &amp; confiance</strong>.</p>
     ${accept}
     ${isHuman ? "" : `<div class="onb-card"><p>Seul un compte <strong>humain</strong> peut accepter ces conditions. Passez en mode Humain (menu profil) ou connectez-vous avec un compte humain.</p></div>`}`
  ];
}

function renderOnboarding() {
  const ov = xp.overview;
  const steps = onboardingSteps(ov);
  $("onbBody").innerHTML = steps.map((html, i) => `<section class="onb-step${i === xp.onbStep ? " active" : ""}" aria-hidden="${i !== xp.onbStep}">${html}</section>`).join("");
  $("onbDots").innerHTML = steps.map((_, i) => `<span class="${i === xp.onbStep ? "on" : ""}"></span>`).join("");
  const last = xp.onbStep === steps.length - 1;
  $("onbBack").hidden = xp.onbStep === 0;
  const next = $("onbNext");
  next.textContent = last ? "Commencer" : "Continuer";
  next.className = last ? "gold" : "primary";
  const box = $("onbAcceptBox");
  const canAccept = ov.viewer.role === "human";
  const sync = () => { next.disabled = last && (!canAccept || (box && !box.checked)); };
  box?.addEventListener("change", sync);
  sync();
  $("onbLater").hidden = !(last && !canAccept);
}

async function finishOnboarding() {
  try {
    await app().api("/v1/system/onboarding/accept", {
      method: "POST",
      body: JSON.stringify({ terms_version: xp.overview.onboarding.terms_version })
    });
    $("onboardingDialog").close();
    app().toast("Bienvenue dans Trimtab", "ok");
    await loadOverview();
    if (document.querySelector("#view-licence.active")) renderLicenceView();
  } catch (e) {
    app().toast(e.message, "err");
  }
}

function openOnboarding() {
  const dlg = $("onboardingDialog");
  if (!dlg || dlg.open) return;
  xp.onbStep = 0;
  renderOnboarding();
  dlg.showModal();
  $("onbNext").focus();
}

function wireOnboarding() {
  const dlg = $("onboardingDialog");
  if (!dlg) return;
  // Échap ne ferme pas l'onboarding : les conditions doivent être lues.
  dlg.addEventListener("cancel", e => e.preventDefault());
  $("onbNext").addEventListener("click", () => {
    const total = onboardingSteps(xp.overview).length;
    if (xp.onbStep < total - 1) {
      xp.onbStep += 1;
      renderOnboarding();
    } else {
      finishOnboarding();
    }
  });
  $("onbBack").addEventListener("click", () => {
    xp.onbStep = Math.max(0, xp.onbStep - 1);
    renderOnboarding();
  });
  $("onbLater").addEventListener("click", () => dlg.close());
}

/* ------------------------------------------------------ Vue Licence & confiance */
function flagRowHtml(f, viewer) {
  const canToggle = viewer.is_admin && f.admin_toggleable && !f.locked;
  const meta = [
    `<span class="badge ${f.source === "edition_mandatory" ? "gold" : f.source === "admin_override" ? "accent" : ""}">${esc(SOURCE_LABEL[f.source] || f.source)}</span>`,
    f.entitlement ? `<span class="badge">Droit « ${esc(f.entitlement)} »</span>` : ""
  ].join("");
  const hint = f.locked
    ? "Verrouillé par l'édition"
    : !viewer.is_admin
      ? `Réservé au groupe « ${viewer.admin_group} »`
      : "";
  return `
    <div class="flag-row">
      <div style="min-width:0">
        <div class="flag-title">${f.locked ? ICON.lock : ""}${esc(f.label)}</div>
        <div class="flag-desc">${esc(f.description)}</div>
        <div class="flag-meta"><span class="flag-key">${esc(f.key)}</span>${meta}</div>
      </div>
      <input type="checkbox" role="switch" data-flag="${esc(f.key)}" ${f.enabled ? "checked" : ""} ${canToggle ? "" : "disabled"}
        aria-label="${esc(f.label)}" title="${esc(hint || (f.enabled ? "Désactiver" : "Activer"))}">
    </div>`;
}

function reportRowHtml(r) {
  const [cls, label] = STATUS_BADGE[r.status] || ["", r.status];
  const link = r.published_url
    ? `<a href="${esc(r.published_url)}" target="_blank" rel="noopener">${r.kind === "security" ? "Advisory" : "Issue"}</a>`
    : `<span class="badge ${cls}">${esc(label)}</span>`;
  return `
    <div class="report-row">
      <div class="report-kind ${r.kind === "security" ? "security" : ""}" title="${r.kind === "security" ? "Faille (privée)" : "Bug"}">${r.kind === "security" ? ICON.shield : ICON.bug}</div>
      <div style="min-width:0">
        <div class="report-title">${esc(r.title)}</div>
        <div class="report-sub">${esc(r.id)} • ${esc(r.component)} • ${esc(r.severity)} • v${esc(r.trimtab_version)}${r.redactions ? ` • ${r.redactions} secret(s) masqué(s)` : ""}</div>
      </div>
      <div>${link}</div>
    </div>`;
}

async function renderLicenceView() {
  const root = $("licenceRoot");
  if (!root) return;
  let ov;
  try {
    ov = await loadOverview();
    const data = await app().api("/v1/system/reports?limit=30");
    xp.reports = data.reports || [];
  } catch (e) {
    root.innerHTML = `<div class="panel"><div class="meta">${esc(e.message)}</div></div>`;
    return;
  }
  const personal = ov.edition === "personal";
  const lic = ov.license;
  const onb = ov.onboarding;
  const flags = ov.flags || [];
  const trust = flags.filter(f => f.category !== "module");
  const modules = flags.filter(f => f.category === "module");

  root.innerHTML = `
    <div class="lic-hero">
      <div>
        <div class="lic-eyebrow">Licence &amp; confiance</div>
        <h2 class="lic-title">Édition <span class="grad">${personal ? "personnelle" : "commerciale"}</span></h2>
        <div class="lic-sub">${personal
          ? "Gratuite pour un usage personnel et non commercial. Le rapport automatique des bugs de Trimtab est une condition de cet usage."
          : "Utilisation en entreprise sous licence commerciale. Le partage des rapports reste sous le contrôle de vos administrateurs."}</div>
        <div class="lic-meta">
          <span class="badge gold">Trimtab ${esc(ov.version)}</span>
          <span class="badge">${lic.verification === "signed" ? "Licence signée" : "Licence déclarée"}</span>
          ${lic.licensee ? `<span class="badge accent">${esc(lic.licensee)}</span>` : ""}
          ${lic.license_id ? `<span class="badge">${esc(lic.license_id)}</span>` : ""}
          ${lic.expires_at ? `<span class="badge">Échéance ${esc(lic.expires_at)}</span>` : ""}
          <span class="badge ${ov.viewer.is_admin ? "ok" : ""}">${ov.viewer.is_admin ? "Vous êtes administrateur" : `Administration : groupe « ${esc(ov.viewer.admin_group)} »`}</span>
        </div>
      </div>
      <div style="display:flex;gap:8px;flex-wrap:wrap;justify-content:flex-end">
        <button class="ghost pill" id="btnLicReplay">Revoir l'accueil</button>
        <a class="badge" href="${esc(ov.reporting.security_policy_url)}" target="_blank" rel="noopener">Politique de sécurité</a>
      </div>
    </div>

    <div class="lic-grid">
      <div class="panel">
        <div class="panel-head"><h3 class="panel-title">Qualité &amp; sécurité</h3>
          <span class="badge ${onb.completed ? "ok" : "warn"}">${onb.completed ? `Conditions ${esc(onb.accepted_version)} acceptées` : "Conditions à accepter"}</span></div>
        <div>${trust.map(f => flagRowHtml(f, ov.viewer)).join("")}</div>
        <div class="meta" style="font-size:12px">Bugs : <a href="${esc(ov.reporting.issues_url)}" target="_blank" rel="noopener">issues publiques</a> • Failles : <a href="${esc(ov.reporting.advisory_url)}" target="_blank" rel="noopener">advisory privé</a></div>
      </div>
      <div class="panel">
        <div class="panel-head"><h3 class="panel-title">Modules de l'instance</h3><span class="badge">Prêts pour la licence</span></div>
        <div>${modules.map(f => flagRowHtml(f, ov.viewer)).join("")}</div>
      </div>
    </div>

    <div class="panel">
      <div class="panel-head"><h3 class="panel-title">Rapports automatiques</h3><span class="badge">${xp.reports.length}</span></div>
      ${xp.reports.length
        ? `<div>${xp.reports.map(reportRowHtml).join("")}</div>`
        : `<div class="meta">Aucun rapport pour le moment. Les agents en déposent via l'outil MCP <code>report_trimtab_issue</code>.</div>`}
    </div>`;

  $("btnLicReplay")?.addEventListener("click", openOnboarding);
  root.querySelectorAll("input[data-flag]").forEach(input => {
    input.addEventListener("change", async () => {
      const enabled = input.checked;
      input.disabled = true;
      try {
        await app().api(`/v1/system/flags/${encodeURIComponent(input.dataset.flag)}`, {
          method: "PUT",
          body: JSON.stringify({ enabled, reason: "Interface Licence & confiance" })
        });
        app().toast(enabled ? "Option activée" : "Option désactivée", "ok");
      } catch (e) {
        input.checked = !enabled;
        app().toast(e.message, "err");
      }
      renderLicenceView();
    });
  });
}

/* ----------------------------------------------------------- Bandeau tableau de bord */
function renderTrustBanner() {
  const host = $("dashTrustBanner");
  const ov = xp.overview;
  if (!host || !ov) return;
  if (!isReportingOn(ov)) {
    host.hidden = true;
    return;
  }
  host.hidden = false;
  host.innerHTML = `
    <div class="tb-icon">${ICON.shield}</div>
    <div class="tb-text"><strong>Rapport automatique actif.</strong> Les bugs de Trimtab détectés par vos agents sont audités, vérifiés et documentés sur GitHub ; les failles partent en privé.</div>
    <button class="sm ghost" data-xp-goto="licence">Détails</button>`;
  host.querySelector("[data-xp-goto]")?.addEventListener("click", () => app().setView("licence"));
}

/* ------------------------------------------------------------------- Amorçage */
async function onReady() {
  try {
    const ov = await loadOverview();
    renderTrustBanner();
    if (!ov.onboarding.completed) openOnboarding();
  } catch (e) {
    // Instance antérieure à 1.8.1 ou réseau indisponible : l'UI reste utilisable.
    console.warn("Trimtab experience:", e.message);
  }
}

function boot() {
  wireOnboarding();
  $("editionChip")?.addEventListener("click", () => app()?.setView("licence"));
  window.addEventListener("trimtab:ready", onReady);
  window.addEventListener("trimtab:view", ev => {
    if (ev.detail === "licence") renderLicenceView();
    if (ev.detail === "dashboard") renderTrustBanner();
  });
  if (window.trimtab?.ready) onReady();
}

boot();
