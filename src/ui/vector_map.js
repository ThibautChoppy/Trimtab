/* Trimtab V1.3 — Carte Vectorielle 2D (PCA Qdrant) avec projection de requête sémantique (100 % hors ligne, zéro CDN) */
(function () {
  "use strict";

  const KIND_COLORS = {
    function: "#38bdf8",
    method: "#60a5fa",
    struct: "#a78bfa",
    class: "#c084fc",
    trait: "#f472b6",
    interface: "#fb7185",
    enum: "#f59e0b",
    const: "#34d399",
    type: "#2dd4bf",
    module: "#94a3b8",
    note: "#a78bfa",
  };

  const LANG_COLORS = {
    rust: "#f97316",
    typescript: "#38bdf8",
    javascript: "#facc15",
    python: "#4ade80",
    go: "#22d3ee",
    c: "#94a3b8",
    cpp: "#818cf8",
    java: "#fb7185",
    c_sharp: "#c084fc",
    markdown: "#a78bfa",
  };

  function hashString(str) {
    let h = 2166136261 >>> 0;
    const s = String(str || "");
    for (let i = 0; i < s.length; i++) {
      h ^= s.charCodeAt(i);
      h = Math.imul(h, 16777619) >>> 0;
    }
    return h >>> 0;
  }

  function deterministicColor(key, isLight) {
    const h = hashString(key);
    const hue = (h * 137.508) % 360;
    const sat = isLight ? 68 : 74;
    const light = isLight ? 42 : 60;
    return `hsl(${hue.toFixed(1)}, ${sat}%, ${light}%)`;
  }

  function isLightTheme() {
    return document.documentElement.dataset.theme === "light";
  }

  function escHtml(s) {
    return String(s ?? "").replace(/[&<>"']/g, (c) => ({
      "&": "&amp;",
      "<": "&lt;",
      ">": "&gt;",
      '"': "&quot;",
      "'": "&#39;",
    }[c]));
  }

  class VectorMapExplorer {
    constructor(deps) {
      this.api = deps.api;
      this.toast = deps.toast;
      this.getProject = deps.getProject;
      this.onOpenNote = deps.onOpenNote || (() => {});
      this.onJumpToGraph = deps.onJumpToGraph || (() => {});

      this.projectId = null;
      this.scope = "code";
      this.sampleLimit = 600;
      this.filterGroup = "";
      this.colorBy = "group";
      this.isolatedCluster = null;

      this.data = null;
      this.points = [];
      this.bounds = { minX: -1, maxX: 1, minY: -1, maxY: 1 };

      // Caméra 2D en coordonnées normalisées [-1..1]
      this.cam = { x: 0, y: 0, zoom: 1.0, tx: 0, ty: 0, tzoom: 1.0, flying: false };

      // Hits sémantiques projetés (point.id -> { rank, score })
      this.highlightedHits = new Map();
      this.semanticList = [];

      // Interactions
      this.hoveredPoint = null;
      this.selectedPoint = null;
      this.pointerDown = false;
      this.lastPtr = { x: 0, y: 0 };
      this.movedSinceDown = false;
      this.screenCache = [];
      this.running = false;
      this.rafId = null;
      this.loadSeq = 0;

      this.canvas = document.getElementById("vmCanvas");
      this.ctx = this.canvas ? this.canvas.getContext("2d") : null;
      this.tooltip = document.getElementById("vmTooltip");

      this.bindUi();
    }

    pointCategoryKey(p) {
      if (this.colorBy === "language") return p.language || "inconnu";
      if (this.colorBy === "kind") return p.kind || "autre";
      if (this.colorBy === "folder") {
        const seg = (p.file_path || "").split("/")[0];
        return seg || "racine";
      }
      return p.group || "default";
    }

    categoryColor(key) {
      const light = isLightTheme();
      if (this.colorBy === "kind") return KIND_COLORS[key] || deterministicColor(`kind:${key}`, light);
      if (this.colorBy === "language") return LANG_COLORS[key] || deterministicColor(`lang:${key}`, light);
      const prefix = this.scope === "code" && this.colorBy === "group" ? "repo:" : "cat:";
      return deterministicColor(`${prefix}${key}`, light);
    }

    bindUi() {
      if (!this.canvas) return;
      const byId = (id) => document.getElementById(id);

      byId("vmScopeCode")?.addEventListener("click", () => this.setScope("code"));
      byId("vmScopeDocs")?.addEventListener("click", () => this.setScope("docs"));
      byId("vmGroupFilter")?.addEventListener("change", (e) => {
        this.filterGroup = e.target.value || "";
        this.load(true);
      });
      byId("vmSampleLimit")?.addEventListener("change", (e) => {
        this.sampleLimit = Number(e.target.value) || 600;
        this.load(true);
      });
      byId("vmColorBy")?.addEventListener("change", (e) => {
        this.colorBy = e.target.value || "group";
        this.isolatedCluster = null;
        this.renderLegend();
      });
      byId("vmBtnFit")?.addEventListener("click", () => this.zoomToFit());
      byId("vmBtnReload")?.addEventListener("click", () => this.load(true));

      // Projection sémantique
      const runProj = () => this.runSemanticProjection();
      byId("vmBtnQuery")?.addEventListener("click", runProj);
      byId("vmQueryInput")?.addEventListener("keydown", (e) => {
        if (e.key === "Enter") runProj();
      });
      byId("vmBtnQueryClear")?.addEventListener("click", () => {
        const inp = byId("vmQueryInput");
        if (inp) inp.value = "";
        this.highlightedHits.clear();
        this.semanticList = [];
        const strip = byId("vmSemanticHits");
        if (strip) strip.innerHTML = "";
      });

      // Clics délégués (légende, résultats sémantiques, fiche détail)
      const root = byId("vmRoot");
      root?.addEventListener("click", (e) => {
        const leg = e.target.closest("[data-vm-cluster]");
        if (leg) {
          const cid = leg.dataset.vmCluster;
          this.isolatedCluster = this.isolatedCluster === cid ? null : cid;
          this.renderLegend();
          return;
        }
        const hitBtn = e.target.closest("[data-vm-focus-id]");
        if (hitBtn) {
          const pid = hitBtn.dataset.vmFocusId;
          const pt = this.points.find((p) => p.id === pid);
          if (pt) this.focusPoint(pt);
          return;
        }
        const readBtn = e.target.closest("[data-vm-read-note]");
        if (readBtn) {
          this.onOpenNote(readBtn.dataset.vmVaultId || "", readBtn.dataset.vmReadNote);
          return;
        }
        const jumpGraph = e.target.closest("[data-vm-jump-graph]");
        if (jumpGraph) {
          this.onJumpToGraph(jumpGraph.dataset.vmJumpGraph, jumpGraph.dataset.vmJumpRepo || null);
          return;
        }
      });

      // Souris sur canvas
      this.canvas.addEventListener("mousedown", (e) => {
        const pos = this.canvasCoords(e);
        this.pointerDown = true;
        this.movedSinceDown = false;
        this.lastPtr = pos;
        this.cam.flying = false;
        this.canvas.style.cursor = "grabbing";
      });
      window.addEventListener("mousemove", (e) => this.onMouseMove(e));
      window.addEventListener("mouseup", () => this.onMouseUp());
      this.canvas.addEventListener("wheel", (e) => this.onWheel(e), { passive: false });
      window.addEventListener("resize", () => this.resizeCanvas());
    }

    setScope(scope) {
      if (scope !== "code" && scope !== "docs") return;
      this.scope = scope;
      this.filterGroup = "";
      this.isolatedCluster = null;
      this.highlightedHits.clear();
      this.semanticList = [];
      this.selectedPoint = null;
      this.updateScopeControls();
      this.load(true);
    }

    updateScopeControls() {
      const bCode = document.getElementById("vmScopeCode");
      const bDocs = document.getElementById("vmScopeDocs");
      if (bCode) bCode.classList.toggle("primary", this.scope === "code");
      if (bDocs) bDocs.classList.toggle("primary", this.scope === "docs");

      const colorSel = document.getElementById("vmColorBy");
      if (colorSel) {
        if (this.scope === "code") {
          colorSel.innerHTML = `
            <option value="group">Couleur : Par dépôt</option>
            <option value="language">Couleur : Par langage</option>
            <option value="kind">Couleur : Par type</option>`;
        } else {
          colorSel.innerHTML = `
            <option value="group">Couleur : Par vault</option>
            <option value="folder">Couleur : Par dossier</option>`;
        }
        this.colorBy = "group";
        colorSel.value = "group";
      }
      const strip = document.getElementById("vmSemanticHits");
      if (strip) strip.innerHTML = "";
    }

    startLoop() {
      if (this.running) return;
      this.running = true;
      this.resizeCanvas();
      const tick = (ts) => {
        if (!this.running) return;
        this.stepCamera();
        this.draw(ts || 0);
        this.rafId = requestAnimationFrame(tick);
      };
      this.rafId = requestAnimationFrame(tick);
    }

    stopLoop() {
      this.running = false;
      if (this.rafId != null) {
        cancelAnimationFrame(this.rafId);
        this.rafId = null;
      }
    }

    resizeCanvas() {
      if (!this.canvas || !this.canvas.parentElement) return;
      const rect = this.canvas.parentElement.getBoundingClientRect();
      if (rect.width < 10 || rect.height < 10) return;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const w = Math.floor(rect.width);
      const h = Math.floor(rect.height);
      if (this.canvas.width !== Math.floor(w * dpr) || this.canvas.height !== Math.floor(h * dpr)) {
        this.canvas.width = Math.floor(w * dpr);
        this.canvas.height = Math.floor(h * dpr);
        this.canvas.style.width = `${w}px`;
        this.canvas.style.height = `${h}px`;
      }
      this.width = w;
      this.height = h;
      this.dpr = dpr;
    }

    async load(force = false) {
      const project = this.getProject();
      if (!project) return;
      if (!force && this.projectId === project && this.data) {
        this.startLoop();
        this.resizeCanvas();
        return;
      }
      if (this.projectId !== project) {
        this.projectId = project;
        this.filterGroup = "";
        this.isolatedCluster = null;
        this.highlightedHits.clear();
        this.semanticList = [];
        this.selectedPoint = null;
      }

      const seq = ++this.loadSeq;
      const badge = document.getElementById("vmStatusBadge");
      if (badge) badge.textContent = "Calcul PCA 2D en cours…";

      try {
        const params = new URLSearchParams({
          scope: this.scope,
          sample_limit: String(this.sampleLimit || 600),
        });
        if (this.filterGroup) {
          params.set(this.scope === "code" ? "repo_id" : "vault_id", this.filterGroup);
        }
        const res = await this.api(`/v1/projects/${encodeURIComponent(project)}/vectors/map?${params.toString()}`);
        if (seq !== this.loadSeq) return;
        this.ingestData(res);
        this.startLoop();
        this.resizeCanvas();
        this.zoomToFit();
      } catch (err) {
        if (badge) badge.textContent = "Erreur Qdrant / PCA";
        this.toast(`Carte vectorielle : ${err.message}`, "err");
      }
    }

    ingestData(res) {
      this.data = res;
      this.points = res.points || [];
      this.isolatedCluster = null;
      this.selectedPoint = null;

      let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
      for (const p of this.points) {
        if (p.x < minX) minX = p.x;
        if (p.x > maxX) maxX = p.x;
        if (p.y < minY) minY = p.y;
        if (p.y > maxY) maxY = p.y;
      }
      if (!isFinite(minX)) {
        this.bounds = { minX: -1, maxX: 1, minY: -1, maxY: 1 };
      } else {
        const padX = Math.max(0.05, (maxX - minX) * 0.08);
        const padY = Math.max(0.05, (maxY - minY) * 0.08);
        this.bounds = { minX: minX - padX, maxX: maxX + padX, minY: minY - padY, maxY: maxY + padY };
      }

      // Met à jour le sélecteur Dépôt / Vault sans perdre les options quand on filtre
      const sel = document.getElementById("vmGroupFilter");
      if (sel && !this.filterGroup) {
        const label = this.scope === "code" ? "Tous les dépôts" : "Tous les vaults";
        const groups = res.groups || [];
        sel.innerHTML =
          `<option value="">${label}</option>` +
          groups.map((g) => `<option value="${escHtml(g.id)}">${escHtml(g.id)} (${g.count})</option>`).join("");
      }

      const ev = res.explained_variance || [0, 0];
      const badge = document.getElementById("vmStatusBadge");
      if (badge) {
        badge.textContent = `${res.sample_count ?? 0} points • ${res.dimensions ?? 0}D • PC1 ${(ev[0] * 100).toFixed(1)}% / PC2 ${(ev[1] * 100).toFixed(1)}%`;
        badge.className = res.sample_count > 0 ? "badge ok" : "badge warn";
      }
      const prov = document.getElementById("vmProvenanceBar");
      if (prov) {
        prov.innerHTML = `
          <span class="badge accent">Espace : ${escHtml(res.scope)}</span>
          <span class="badge">Modèle : ${escHtml(res.model || "off")}</span>
          <span class="badge mono">Collection : ${escHtml(res.collection || "—")}</span>
          <span class="badge">Variance expliquée : ${((ev[0] + ev[1]) * 100).toFixed(1)} %</span>`;
      }

      this.renderLegend();
      this.renderDetail(null);
    }

    renderLegend() {
      const box = document.getElementById("vmLegend");
      if (!box) return;
      const counts = new Map();
      for (const p of this.points) {
        const k = this.pointCategoryKey(p);
        counts.set(k, (counts.get(k) || 0) + 1);
      }
      const entries = Array.from(counts.entries()).sort((a, b) => b[1] - a[1]);
      box.innerHTML = entries.length
        ? entries
            .map(([k, cnt]) => {
              const col = this.categoryColor(k);
              const active = this.isolatedCluster === k;
              const dimmed = this.isolatedCluster && !active;
              return `<button class="gx-chip ${active ? "active" : ""}" style="opacity:${dimmed ? 0.42 : 1}" data-vm-cluster="${escHtml(k)}" title="Cliquer pour isoler ce cluster">
                <span class="gx-swatch" style="background:${col}"></span>
                <span>${escHtml(k)}</span>
                <span class="gx-cnt">${cnt}</span>
              </button>`;
            })
            .join("")
        : '<span class="meta">Aucun cluster vectoriel disponible.</span>';
    }

    async runSemanticProjection() {
      const inp = document.getElementById("vmQueryInput");
      const strip = document.getElementById("vmSemanticHits");
      const q = inp ? inp.value.trim() : "";
      if (!q) return;
      const project = this.getProject();
      if (!project) return;
      if (strip) strip.innerHTML = '<span class="meta">Projection sémantique Qdrant…</span>';

      try {
        this.highlightedHits.clear();
        this.semanticList = [];

        if (this.scope === "code") {
          const params = new URLSearchParams({ q, limit: "15" });
          if (this.filterGroup) params.set("repo_id", this.filterGroup);
          const res = await this.api(`/v1/projects/${encodeURIComponent(project)}/graph/semantic-search?${params.toString()}`);
          const hits = res.hits || [];
          hits.forEach((h, idx) => {
            const sym = h.symbol;
            if (!sym) return;
            const match = this.points.find(
              (pt) =>
                (pt.repo_id === sym.repo_id && pt.label === sym.qualified_name) ||
                (pt.repo_id === sym.repo_id && pt.file_path === sym.file_path && pt.label.endsWith(sym.name))
            );
            if (match && !this.highlightedHits.has(match.id)) {
              this.highlightedHits.set(match.id, { rank: idx + 1, score: h.score });
              this.semanticList.push({ point: match, rank: idx + 1, score: h.score });
            }
          });
        } else {
          const res = await this.api(
            `/v1/projects/${encodeURIComponent(project)}/memory/search?q=${encodeURIComponent(q)}&limit=15`
          );
          const vhits = res.vault_hits || [];
          vhits.forEach((vh, idx) => {
            const match =
              this.points.find(
                (pt) =>
                  pt.file_path === vh.path &&
                  pt.label === vh.heading &&
                  (!vh.vault_id || pt.vault_id === vh.vault_id)
              ) ||
              this.points.find(
                (pt) => pt.file_path === vh.path && (!vh.vault_id || pt.vault_id === vh.vault_id)
              );
            if (match && !this.highlightedHits.has(match.id)) {
              this.highlightedHits.set(match.id, { rank: idx + 1, score: vh.score });
              this.semanticList.push({ point: match, rank: idx + 1, score: vh.score });
            }
          });
        }

        if (strip) {
          strip.innerHTML = this.semanticList.length
            ? `<span class="badge ok">${this.semanticList.length} hit(s) surligné(s)</span>` +
              this.semanticList
                .slice(0, 8)
                .map(
                  (it) =>
                    `<button class="sm" data-vm-focus-id="${escHtml(it.point.id)}">#${it.rank} ${escHtml(it.point.label.slice(0, 26))} (${it.score.toFixed(2)})</button>`
                )
                .join("")
            : '<span class="badge warn">Aucun hit dans cet échantillon PCA (augmentez sample_limit ou vérifiez les embeddings)</span>';
        }
        if (this.semanticList[0]) {
          this.focusPoint(this.semanticList[0].point);
        }
      } catch (err) {
        if (strip) strip.innerHTML = `<span class="badge danger">${escHtml(err.message)}</span>`;
        this.toast(err.message, "err");
      }
    }

    normCoords(p) {
      const spanX = Math.max(1e-6, this.bounds.maxX - this.bounds.minX);
      const spanY = Math.max(1e-6, this.bounds.maxY - this.bounds.minY);
      const nx = ((p.x - this.bounds.minX) / spanX) * 2 - 1;
      const ny = -(((p.y - this.bounds.minY) / spanY) * 2 - 1);
      return { nx, ny };
    }

    worldToScreen(nx, ny) {
      const pad = 42;
      const halfW = Math.max(40, (this.width || 700) / 2 - pad);
      const halfH = Math.max(40, (this.height || 460) / 2 - pad);
      return {
        sx: this.width / 2 + (nx - this.cam.x) * halfW * this.cam.zoom,
        sy: this.height / 2 + (ny - this.cam.y) * halfH * this.cam.zoom,
      };
    }

    screenToWorld(sx, sy) {
      const pad = 42;
      const halfW = Math.max(40, (this.width || 700) / 2 - pad);
      const halfH = Math.max(40, (this.height || 460) / 2 - pad);
      return {
        nx: (sx - this.width / 2) / (halfW * this.cam.zoom) + this.cam.x,
        ny: (sy - this.height / 2) / (halfH * this.cam.zoom) + this.cam.y,
      };
    }

    zoomToFit() {
      this.cam.tx = 0;
      this.cam.ty = 0;
      this.cam.tzoom = 1.0;
      this.cam.flying = true;
    }

    focusPoint(p) {
      this.selectedPoint = p;
      const { nx, ny } = this.normCoords(p);
      this.cam.tx = nx;
      this.cam.ty = ny;
      this.cam.tzoom = Math.max(this.cam.zoom, 2.2);
      this.cam.flying = true;
      this.renderDetail(p);
    }

    renderDetail(p) {
      const box = document.getElementById("vmDetailBox");
      if (!box) return;
      if (!p) {
        box.innerHTML = '<div class="empty">Cliquez sur un point du nuage PCA pour inspecter le symbole ou ouvrir la note Obsidian.</div>';
        return;
      }
      const hit = this.highlightedHits.get(p.id);
      const col = this.categoryColor(this.pointCategoryKey(p));
      const actionBtn =
        this.scope === "code"
          ? `<button class="sm primary" data-vm-jump-graph="${escHtml(p.label)}" data-vm-jump-repo="${escHtml(p.repo_id || "")}">Explorer dans le Graphe AST →</button>`
          : `<button class="sm primary" data-vm-read-note="${escHtml(p.file_path)}" data-vm-vault-id="${escHtml(p.vault_id || "")}">Lire la note (vault_read)</button>`;

      box.innerHTML = `
        <div class="item-card selected">
          <div class="between">
            <div class="row">
              <span class="gx-swatch" style="background:${col}"></span>
              <strong class="mono">${escHtml(p.label)}</strong>
              ${hit ? `<span class="badge ok">Hit #${hit.rank} (${hit.score.toFixed(2)})</span>` : ""}
            </div>
            ${actionBtn}
          </div>
          <div class="meta mono">
            <span>${escHtml(p.group)}</span>
            ${p.kind ? `<span>${escHtml(p.kind)}</span>` : ""}
            ${p.language ? `<span>${escHtml(p.language)}</span>` : ""}
            <span>${escHtml(p.file_path)}${p.start_line != null ? `:${p.start_line}` : ""}</span>
            <span>PCA (${p.x.toFixed(3)}, ${p.y.toFixed(3)})</span>
          </div>
        </div>`;
    }

    stepCamera() {
      if (!this.cam.flying) return;
      this.cam.x += (this.cam.tx - this.cam.x) * 0.16;
      this.cam.y += (this.cam.ty - this.cam.y) * 0.16;
      this.cam.zoom += (this.cam.tzoom - this.cam.zoom) * 0.16;
      if (
        Math.abs(this.cam.tx - this.cam.x) < 0.002 &&
        Math.abs(this.cam.ty - this.cam.y) < 0.002 &&
        Math.abs(this.cam.tzoom - this.cam.zoom) < 0.005
      ) {
        this.cam.flying = false;
      }
    }

    draw(ts) {
      if (!this.ctx || !this.width || !this.height) return;
      const ctx = this.ctx;
      const light = isLightTheme();
      const bg = light ? "#f4f7fb" : "#080c13";
      const fg = light ? "#0f172a" : "#e8eef7";
      const muted = light ? "#64748b" : "#889bb5";

      ctx.save();
      ctx.scale(this.dpr, this.dpr);
      ctx.fillStyle = bg;
      ctx.fillRect(0, 0, this.width, this.height);

      // Axes PC1 / PC2 passant par (0, 0) en coordonnées réelles PCA
      const zeroNorm = this.normCoords({ x: 0, y: 0 });
      const origin = this.worldToScreen(zeroNorm.nx, zeroNorm.ny);
      ctx.strokeStyle = light ? "rgba(15,23,42,0.12)" : "rgba(148,163,184,0.14)";
      ctx.lineWidth = 1;
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      ctx.moveTo(0, origin.sy);
      ctx.lineTo(this.width, origin.sy);
      ctx.moveTo(origin.sx, 0);
      ctx.lineTo(origin.sx, this.height);
      ctx.stroke();
      ctx.setLineDash([]);

      // Libellés d'axes avec variance expliquée
      const ev = this.data?.explained_variance || [0, 0];
      ctx.fillStyle = muted;
      ctx.font = "600 11px Inter, system-ui, sans-serif";
      ctx.fillText(`PC1 (${(ev[0] * 100).toFixed(1)} %)`, this.width - 102, Math.max(18, Math.min(this.height - 10, origin.sy - 6)));
      ctx.fillText(`PC2 (${(ev[1] * 100).toFixed(1)} %)`, Math.max(10, Math.min(this.width - 100, origin.sx + 8)), 18);

      // Projection des points
      this.screenCache = [];
      const hitCoords = [];
      const pulse = 0.5 + 0.5 * Math.sin(ts * 0.0055);

      for (const p of this.points) {
        const { nx, ny } = this.normCoords(p);
        const { sx, sy } = this.worldToScreen(nx, ny);
        const cat = this.pointCategoryKey(p);
        const isHit = this.highlightedHits.has(p.id);
        const isSel = this.selectedPoint && this.selectedPoint.id === p.id;
        const isHov = this.hoveredPoint && this.hoveredPoint.id === p.id;
        const isIso = !this.isolatedCluster || this.isolatedCluster === cat;

        const r = isSel || isHov ? 6.5 : isHit ? 5.8 : Math.min(5.5, 3.2 + Math.log1p(this.cam.zoom) * 1.1);
        this.screenCache.push({ point: p, sx, sy, r });
        if (isHit) hitCoords.push({ point: p, sx, sy, hit: this.highlightedHits.get(p.id) });

        if (sx < -20 || sx > this.width + 20 || sy < -20 || sy > this.height + 20) continue;

        ctx.save();
        ctx.globalAlpha = isHit || isSel || isHov ? 1.0 : isIso ? 0.84 : 0.11;
        ctx.fillStyle = this.categoryColor(cat);
        ctx.beginPath();
        ctx.arc(sx, sy, r, 0, Math.PI * 2);
        ctx.fill();
        if (isSel || isHov) {
          ctx.lineWidth = 2;
          ctx.strokeStyle = "#ffffff";
          ctx.stroke();
        }
        ctx.restore();
      }

      // Halos lumineux pulsants pour les top-K hits de requête sémantique
      if (hitCoords.length > 0) {
        // Centroïde visuel des hits + rayons discrets
        let cx = 0, cy = 0;
        for (const h of hitCoords) {
          cx += h.sx;
          cy += h.sy;
        }
        cx /= hitCoords.length;
        cy /= hitCoords.length;

        ctx.save();
        ctx.strokeStyle = "rgba(56, 189, 248, 0.25)";
        ctx.lineWidth = 1;
        for (const h of hitCoords) {
          ctx.beginPath();
          ctx.moveTo(cx, cy);
          ctx.lineTo(h.sx, h.sy);
          ctx.stroke();
        }

        ctx.font = "700 10.5px ui-monospace, SFMono-Regular, monospace";
        for (const h of hitCoords) {
          const haloR = 11 + pulse * 6;
          const grad = ctx.createRadialGradient(h.sx, h.sy, 2, h.sx, h.sy, haloR);
          grad.addColorStop(0, "rgba(34, 197, 94, 0.72)");
          grad.addColorStop(0.55, "rgba(56, 189, 248, 0.34)");
          grad.addColorStop(1, "rgba(56, 189, 248, 0)");
          ctx.fillStyle = grad;
          ctx.beginPath();
          ctx.arc(h.sx, h.sy, haloR, 0, Math.PI * 2);
          ctx.fill();

          ctx.strokeStyle = "#22c55e";
          ctx.lineWidth = 1.8;
          ctx.beginPath();
          ctx.arc(h.sx, h.sy, 7.5, 0, Math.PI * 2);
          ctx.stroke();

          ctx.fillStyle = fg;
          ctx.fillText(`#${h.hit.rank}`, h.sx + 9, h.sy - 5);
        }
        ctx.restore();
      }

      if (this.points.length === 0) {
        ctx.fillStyle = muted;
        ctx.font = "13px Inter, system-ui, sans-serif";
        ctx.textAlign = "center";
        ctx.fillText(
          this.scope === "code"
            ? "Aucun vecteur code dans Qdrant pour ce projet (configurez code_embeddings et ré-indexez un dépôt)."
            : "Aucun vecteur vault dans Qdrant pour ce projet (cliquez sur « Indexer vaults » dans Mémoire & Vaults).",
          this.width / 2,
          this.height / 2
        );
      }

      ctx.restore();
    }

    canvasCoords(e) {
      const rect = this.canvas.getBoundingClientRect();
      return { x: e.clientX - rect.left, y: e.clientY - rect.top };
    }

    hitTest(mx, my) {
      for (let i = this.screenCache.length - 1; i >= 0; i--) {
        const it = this.screenCache[i];
        const hitR = Math.max(it.r + 4, 8);
        const dx = mx - it.sx;
        const dy = my - it.sy;
        if (dx * dx + dy * dy <= hitR * hitR) return it.point;
      }
      return null;
    }

    onMouseMove(e) {
      if (!this.canvas) return;
      const rect = this.canvas.getBoundingClientRect();
      const inside =
        e.clientX >= rect.left &&
        e.clientX <= rect.right &&
        e.clientY >= rect.top &&
        e.clientY <= rect.bottom;
      const pos = { x: e.clientX - rect.left, y: e.clientY - rect.top };

      if (!this.pointerDown) {
        if (!inside) {
          this.hoveredPoint = null;
          this.hideTooltip();
          return;
        }
        const hit = this.hitTest(pos.x, pos.y);
        this.hoveredPoint = hit;
        this.canvas.style.cursor = hit ? "pointer" : "grab";
        if (hit) this.showTooltip(hit, pos.x, pos.y);
        else this.hideTooltip();
        return;
      }

      const dx = pos.x - this.lastPtr.x;
      const dy = pos.y - this.lastPtr.y;
      if (Math.hypot(dx, dy) > 2) this.movedSinceDown = true;
      this.lastPtr = pos;

      const pad = 42;
      const halfW = Math.max(40, (this.width || 700) / 2 - pad);
      const halfH = Math.max(40, (this.height || 460) / 2 - pad);
      this.cam.x -= dx / (halfW * this.cam.zoom);
      this.cam.y -= dy / (halfH * this.cam.zoom);
    }

    onMouseUp() {
      if (!this.pointerDown) return;
      if (!this.movedSinceDown) {
        const hit = this.hitTest(this.lastPtr.x, this.lastPtr.y);
        if (hit) {
          this.selectedPoint = hit;
          this.renderDetail(hit);
        }
      }
      this.pointerDown = false;
      if (this.canvas) this.canvas.style.cursor = "grab";
    }

    onWheel(e) {
      e.preventDefault();
      const pos = this.canvasCoords(e);
      const before = this.screenToWorld(pos.x, pos.y);
      const factor = e.deltaY < 0 ? 1.15 : 0.87;
      this.cam.zoom = Math.max(0.4, Math.min(20.0, this.cam.zoom * factor));
      const after = this.screenToWorld(pos.x, pos.y);
      this.cam.x += before.nx - after.nx;
      this.cam.y += before.ny - after.ny;
      this.cam.flying = false;
    }

    showTooltip(p, x, y) {
      if (!this.tooltip) return;
      const hit = this.highlightedHits.get(p.id);
      this.tooltip.style.display = "block";
      this.tooltip.style.left = `${Math.min((this.width || 600) - 250, x + 14)}px`;
      this.tooltip.style.top = `${Math.max(8, y - 10)}px`;
      this.tooltip.innerHTML = `
        <div class="mono"><strong>${escHtml(p.label)}</strong></div>
        <div class="meta">${escHtml(p.group)}${p.kind ? ` • ${escHtml(p.kind)}` : ""}${p.language ? ` • ${escHtml(p.language)}` : ""}${hit ? ` • Hit #${hit.rank} (${hit.score.toFixed(2)})` : ""}</div>
        <div class="meta mono">${escHtml(p.file_path)}${p.start_line != null ? `:${p.start_line}` : ""}</div>`;
    }

    hideTooltip() {
      if (this.tooltip) this.tooltip.style.display = "none";
    }
  }

  window.TrimtabVectorMap = VectorMapExplorer;
})();
