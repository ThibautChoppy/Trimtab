# Changelog — Trimtab

Toutes les évolutions notables du moteur **Trimtab** sont consignées ici.

## [1.7.0] — 2026-12-10

### Ajouté
- **Moteur d'exécution de commandes distantes Zero Trust (`src/exec/`, `src/pack/exec.rs`, migration `0004_exec_runs.sql`)** :
  - Désactivé par défaut (*fail-closed*, `enabled: false`) tant qu'aucun `exec.yaml` valide n'est déclaré dans le pack projet (modèle générique `packs/default/exec.example.yaml`, validation via `trimtab validate-pack`).
  - Interface découplée `trait ExecTransport: Send + Sync` avec implémentation prioritaire **`SshExecTransport`** durcie : clé privée Ed25519 / certificat SSH chargé **exclusivement via `<VAR>_FILE`** en fichier éphémère `0600` (effacé et écrasé au `Drop`), `StrictHostKeyChecking=yes` avec empreinte `known_host_fingerprint` épinglée (`SHA256:...` vérifié cryptographiquement ou clé publique OpenSSH), mode non-interactif (`BatchMode=yes`, zéro forwarding, timeout strict avec `kill_on_drop`).
  - Politique à 3 classes (`src/exec/policy.rs`) : `read_only` (allowlist stricte sans métacaractères shell, liée à une `task_id` active détenue par la session), `write` (`become: false`, approbation humaine bloquante obligatoire) et `privileged` (`become: true` / `sudo -n`, refusé si `allow_become: false`, sinon approbation humaine explicite obligatoire).
  - Intégrité cryptographique & anti-rejeu : empreinte `command_sha256` recalculée et vérifiée à l'approbation, usage unique atomique (`consumed_at IS NULL`), expiration TTL stricte, contrainte SQLite `CHECK (approved_by IS NULL OR approved_by_role = 'human')`, liaison automatique à une `user_wait` bloquante.
  - Filtre anti-fuite de secrets obligatoire (`src/exec/redact.rs`, 0 dépendance regex) masquant Bearer/JWT, clés privées PEM, `ghp_`/`github_pat_`, `SCW*`, OpenBao `hvs.`/`s.`, `AKIA*`, `glpat-`, `sk-` et paires `*_SECRET*`/`*_TOKEN*`/`PASSWORD=` avant persistance SQLite et retour MCP/REST, avec troncature UTF-8 bornée (`64 KiB` par défaut).
  - **3 outils MCP** (`exec_run`, `exec_status`, `exec_list`, **41 outils MCP** au total), routes REST (`/v1/projects/{id}/exec*` et `/api/projects/{id}/exec*` avec `approve`/`reject` réservés au rôle `human` + pont de résolution `user_wait`), événements SSE (`exec.pending`, `exec.approved`, `exec.finished`, `exec.rejected`), métriques Prometheus (`trimtab_exec_runs_total`, `trimtab_exec_pending_approvals`, `trimtab_exec_duration_seconds`), sauvegarde/restauration JSON incluant `exec_runs`, et UI Apple HIG (carte d'approbation dans la Boîte d'attentes avec badge rouge `BECOME / SUDO`, commande monospace, SHA-256, compte à rebours TTL, boutons `Approuver & Exécuter` / `Refuser` et panneau dédié **Exécutions** avec `stdout`/`stderr` pliables).
  - Tests unitaires (10 nouveaux tests `pack::exec`, `exec::policy`, `exec::redact`, `exec::transport`) et suite d'intégration dédiée `tests/lot_exec.rs` (3 scénarios complets : fail-closed, `read_only` + redaction + métacaractères/denied, `become: true`/`write` + blocage auto-approbation `agent` 403 + approbation `human` + anti-rejeu 409 + intégrité SHA-256 409 + expiration TTL 410 + SSE + `/metrics` + backup/restore + UI — **131 tests verts, 0 échec, 0 warning `clippy`** dans `trimtab-dev`).

## [1.6.0] — 2026-12-10

### Ajouté
- **Studio de design vectoriel local-first 100 % Rust (`src/design/`, ADR D016)** intégré à **[`ZSeven-W/openpencil`](https://github.com/ZSeven-W/openpencil)** (`v0.9.x`, licence MIT, moteur pur Rust `wgpu` + `jian-render` + `jian-text` + PDF `krilla`, format JSON `.op` Git-first) :
  - Trait découplé `DesignAdapter: Send + Sync` et moteur `DesignEngine` injecté dans `AppState` (mode dégradé propre `disabled` | `unreachable` | `live` | `headless` sans jamais bloquer Trimtab ni contourner `ProtocolEngine`).
  - `OpenPencilAdapter` à double transport :
    1. **Live HTTP MCP** (`POST /mcp` avec auto-découverte JSON de `~/.openpencil/.op-mcp-port`, ping identitaire `openpencil-mcp`, handshake `initialize` et en-tête `X-OpenPencil-Token` ou secret `token_env` / `*_FILE`).
    2. **Repli Headless file-backed** (`openpencil-desktop --mcp <path.op>`, JSON-RPC NDJSON stdio avec timeout strict et 0 Mo de RAM au repos) + import `.fig` natif via `op import:figma`.
- **Configuration multi-projets & sécurité stricte (`src/pack/design.rs`)** :
  - Support déclaratif via `packs/<projet>/design.yaml` (`files.design`) ou bloc inline `design:` dans `pack.yaml` (modèle `packs/default/design.example.yaml`).
  - `read_only: true` par défaut (bloque `design_apply`, `design_import_figma`, les écritures disque et les outils bruts mutatifs).
  - Confinement disque anti-path-traversal par canonicalisation sur `workspace_roots` et `TRIMTAB_DESIGN_ROOT` (`/design`), plus politique allowlist/denylist sur `design_call_raw`.
- **Façade MCP curatée (`src/mcp/mod.rs`)** : 9 outils compacts scopés par `project_id` (**38 outils MCP** au total) — `design_status`, `design_list_files`, `design_inspect`, `design_screenshot` (avec `record_evidence` automatique optionnel), `design_apply`, `design_lint`, `design_export_code`, `design_import_figma`, `design_call_raw`.
- **API HTTP REST, OpenAPI 3.1, `/healthz`, CLI & Micro-UI** :
  - 9 endpoints sous `/v1/projects/{project_id}/design/*` (`src/api/design_handlers.rs`, portant le contrat OpenAPI à **81 routes**), résumé léger `design` dans `/healthz`.
  - Sous-commandes CLI `trimtab design {status,files,inspect,screenshot,lint,export-code,import-figma}` (`src/cli/design.rs`) et sonde non bloquante dans `trimtab doctor`.
  - Encart léger **Studio Design** dans le tableau de bord de la Micro-UI embarquée (statut OpenPencil + fichiers `.op` détectés, 0 CDN, 0 dépendance).
- **Tests (`tests/lot15_v1_6_design.rs`)** : serveur mock JSON-RPC HTTP avec vérification `X-OpenPencil-Token`, stubs headless/CLI portables Linux & Windows, tests `disabled`/`unreachable`, `read_only`, path traversal, timeout, `record_evidence` SQLite et intégration MCP/OpenAPI/UI (**118 tests verts**, 0 warning `clippy`).

## [1.5.2] — 2026-12-09

### Corrigé & amélioré
- Résolution complète du nom d'utilisateur OIDC (Zitadel, Keycloak, IdP standards) via `userinfo_endpoint` caché (TTL/LRU borné, vérification `sub`, sans altération du rôle D010) et lecture UTF-8 de `id_token` côté UI.
- Passe UX/UI responsive multi-écrans (Ultrawide `100 %` sur Kanban/Graphe → Tablette → Mobile avec sidebar off-canvas et tiroir `<dialog>` plein écran).

## [1.5.1] — 2026-12-09

### Modifié
- Modularisation de l'UI embarquée (`tokens.css`, `components.css`, `app.js` via `include_str!`), Top Layer natif (`<dialog>`, `[popover]`), couleurs `oklch`, `corner-shape: squircle`, `@container` queries, switches `role="switch"`, tri `aria-sort` et combobox filtrable.

## [1.5.0] — 2026-12-09

### Modifié
- Refonte UX/UI inspirée Apple HIG (thèmes *Obsidian Pro* & *Porcelain*, palette **Spotlight `⌘K`**, tiroir latéral inspecteur de tâche, vue Tableau/Liste).

## [1.4.2] — 2026-12-08

### Corrigé & amélioré
- Correctif rendu WebGL2/WebGPU 3D grands graphes (clipping plan proche, centroïdes 3D, double passe `baseEdges`/`focusEdges`, anti-collision AABB).
- Parcours guidé 1-clic des portes humaines (`user_wait`) et transitions jusqu'à `clos`.

## [1.4.1] — 2026-12-07

### Ajouté
- Temps réel natif SSE (`GET /v1/projects/{project_id}/events`) + client UI `EventSource` sans polling.
- Sauvegarde atomique à chaud SQLite WAL (`VACUUM INTO`) + export/restauration JSON portable (`trimtab backup`/`restore`).
- Exposition MCP `release_task` et alignement `session_id`.
