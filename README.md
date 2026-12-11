# Trimtab

**Trimtab** est un moteur multi-projets léger et 100 % dockerisé (Rust + SQLite WAL + Qdrant) qui :
1. **Cadre vos agents IA** (machine à états à portes vérifiées, boîte d'attentes humaine non contournable, Inbox, urgences Push/Pop) ;
2. **Maintient votre graphe de code AST (9 langages)** et la **mémoire vectorielle Qdrant** sans bind-mount de dépôts ;
3. **Réplique vos dépôts multi-forges** (9 providers Git : Forgejo, GitHub, GitLab, Gitea, Codeberg, Bitbucket, Azure DevOps, Gogs, Generic Git) avec garde-fou anti-force-push ;
4. **Fournit un Conseiller Cognitif & un Agent de Veille Technologique (« Tech Radar »)** strictement en lecture seule (`advisory_only: true`) : *Catching JiT Tests*, revue avocat du diable, triage Inbox, Catalogue de Ressources approuvées et veille releases/dépôts émergents ;
5. **Offre un vrai Step 0 Néophyte clé en main** : création/édition guidée de projets depuis l'UI Web (`/data/packs`), template open-source de Vault Projet Obsidian (`templates/project-vault/`), et copie 1 clic `AGENTS.md` / `CLAUDE.md` & snippet MCP ;
6. **Connecte un Studio de Design vectoriel local-first 100 % Rust** (`ZSeven-W/openpencil` v0.9.x, MIT, `wgpu`, fichiers JSON `.op` Git-first) via une **façade MCP curatée de 9 outils `design_*`** (Live HTTP + fallback Headless 0 Mo RAM au repos + `record_evidence` auto, `read_only` par défaut).

> **Source-Available (double licence)** : gratuit pour un usage privé, personnel, académique ou non commercial sous [**PolyForm Noncommercial License 1.0.0**](LICENSE) (voir [NOTICE](NOTICE)). Toute utilisation commerciale ou en entreprise requiert une [**licence commerciale**](COMMERCIAL-LICENSE.md).

---

## Guide 5 minutes (sans connaître Docker, OpenBao ni Zitadel)

### Étape 1 — Prérequis (1 seule installation)
Installez **Docker Desktop** (Windows/macOS) ou **Docker Engine + Compose** (Linux). Aucune installation de Rust n'est nécessaire.

### Étape 2 — Démarrer Trimtab en 1 commande
Dans un terminal, à la racine du dépôt :

```powershell
# 1. Copier la configuration par défaut (mode solo local)
Copy-Item .env.example .env

# 2. Construire et démarrer Trimtab + Qdrant
docker compose up -d --build
```

*(Sous Linux/macOS, utilisez `cp .env.example .env` puis `docker compose up -d --build`.)*

### Étape 3 — Vérifier que tout est vert
```powershell
# Auto-diagnostic complet en 1 commande
.\trimtab.cmd doctor
```

Vous pouvez maintenant ouvrir :
- **Interface Web (Poste de pilotage & Admin)** : `http://127.0.0.1:7420/`
- **Santé JSON** : `http://127.0.0.1:7420/healthz`
- **Métriques Prometheus / VictoriaMetrics** : `http://127.0.0.1:7420/metrics`
- **Contrat OpenAPI 3.1** : `http://127.0.0.1:7420/openapi.json`
- **Endpoint MCP HTTP (agents IA)** : `http://127.0.0.1:7420/mcp`

### Étape 4 — Créer votre premier projet en 10 secondes (UI Web ou CLI + Vault Obsidian)
- **Depuis l'UI Web (sans éditer de YAML)** : ouvrez `http://127.0.0.1:7420/`, cliquez sur **+ Projet** (onglet **Projets & Step 0**), suivez le parcours guidé en 6 étapes (gouvernance, règles sécurité, dépôts Git, vaults Obsidian, catalogue de ressources, inférence LM Studio/Ollama/OpenAI) avec validation live et rechargement à chaud, puis copiez en 1 clic `AGENTS.md` / `CLAUDE.md` et le snippet MCP. Les packs créés en UI sont persistés dans `/data/packs` et fusionnés sans écrasement silencieux avec `/config/packs:ro` (mutations réservées au rôle `human` sous OIDC).
- **Depuis la CLI avec Vault Projet Obsidian prêt à ouvrir** :
```powershell
# Instancie .env, packs/mon-projet/ ET un Vault Obsidian complet (templates/project-vault/)
docker compose --profile dev run --rm trimtab-dev cargo run -- init --project mon-projet --name "Mon Projet" --vault ./mon-vault-obsidian
```
Ouvrez ensuite `./mon-vault-obsidian` dans Obsidian (*Ouvrir un dossier comme coffre*).

---

## Recettes prêtes à copier

### A. Activer l'authentification OIDC / Zitadel (Web PKCE + rôles `human`/`agent`)
1. Dans **Zitadel**, créez un projet avec les rôles `human` et `agent`, et une application **User Agent (PKCE)** :
   - **Redirect URI** : `https://<votre-trimtab>/auth/callback` (ou `http://127.0.0.1:7420/auth/callback` en local)
   - Activez **Access Token JWT** et l'inclusion des rôles (`urn:zitadel:iam:org:project:roles`).
2. Dans `.env` :
   ```env
   TRIMTAB_OIDC_ISSUER=https://auth.votre-domaine.tld
   TRIMTAB_OIDC_CLIENT_ID=<client_id_pkce>
   TRIMTAB_OIDC_ROLE_CLAIM=urn:zitadel:iam:org:project:roles
   TRIMTAB_OIDC_HUMAN_ROLE=human
   TRIMTAB_OIDC_AGENT_ROLE=agent
   ```
3. Redémarrez (`docker compose up -d`) et vérifiez avec `.\trimtab.cmd doctor`.
   - L'UI affiche automatiquement le bouton **« Se connecter (OIDC PKCE) »** (aucun toast `401` avant connexion ; le jeton Bearer manuel reste disponible dans « Mode avancé »).
   - Par sécurité (D010), l'option CLI `--as-human` en écriture SQLite directe est automatiquement bloquée dès que `TRIMTAB_OIDC_ISSUER` est actif.

### B. Secrets OpenBao / Docker secrets (`*_FILE`), Vault monté et Qdrant externe
- **Secrets `*_FILE`** : montez votre dossier de secrets en lecture seule via `TRIMTAB_SECRETS_DIR=/chemin/secrets` (monté sur `/run/secrets:ro`). Pour toute variable `MON_SECRET` déclarée dans `repos.yaml` ou `inference.yaml`, Trimtab lit automatiquement `MON_SECRET_FILE` en priorité.
- **Multi-vaults Obsidian & lecture MCP sécurisée** : montez vos vaults sous `TRIMTAB_VAULT_DIR=/chemin/vaults` (`/vault:ro`, confiné sous `TRIMTAB_VAULT_ROOT`), déclarez `vaults:` (`[{ id, name, path, role }]`, rétrocompatible avec `vault_dir:`) dans `pack.yaml`, puis :
  ```bash
  # Indexer tous les vaults déclarés (ou un vault ciblé avec {"vault_id": "principal"})
  curl -X POST http://127.0.0.1:7420/v1/projects/<projet>/memory/index-vault -H "Content-Type: application/json" -d '{"all": true}'
  # Lister / lire les notes en toute sécurité (anti-path-traversal, aussi en MCP : vault_list / vault_read)
  curl "http://127.0.0.1:7420/v1/projects/<projet>/vault/list?vault_id=principal&prefix=01-Plan"
  curl "http://127.0.0.1:7420/v1/projects/<projet>/vault/read?vault_id=principal&path=00-Accueil.md"
  ```
- **Qdrant externe déjà déployé** (évite de lancer un second conteneur Qdrant) :
  ```bash
  TRIMTAB_QDRANT_URL=http://qdrant-externe:6333 \
    docker compose --profile external-qdrant up -d trimtab-external-qdrant
  ```
- **Instances isolées sur la même machine** : aucun `container_name` n'est codé en dur ; isolez plusieurs instances avec `docker compose -p trimtab-test -e TRIMTAB_PORT=7421 up -d`.

### C. Ré-indexer les dépôts (AST + vecteurs Qdrant) & recherche sémantique filtrée
Lorsque `code_embeddings` est actif dans `inference.yaml`, `graph/reindex` synchronise automatiquement les vecteurs des symboles dans Qdrant (en plus des tables SQLite AST) :
```bash
# Un dépôt déclaré dans repos.yaml (lit clone_url, branch et token_env automatiquement)
curl -X POST http://127.0.0.1:7420/v1/projects/<projet>/graph/reindex \
  -H "Content-Type: application/json" -d '{"repo_id": "core"}'

# Tous les dépôts ayant `codegraph.enabled: true` dans repos.yaml
curl -X POST http://127.0.0.1:7420/v1/projects/<projet>/graph/reindex \
  -H "Content-Type: application/json" -d '{"all": true}'

# Recherche AST ou sémantique filtrée par repo_id / language / path_prefix (aussi en MCP : graph_search / graph_semantic_search)
curl "http://127.0.0.1:7420/v1/projects/<projet>/graph/search?q=token&language=rust&path_prefix=src/security/"
curl "http://127.0.0.1:7420/v1/projects/<projet>/graph/semantic-search?q=v%C3%A9rification%20jwt&language=rust&path_prefix=src/"
```

### C bis. Catalogue de Ressources & Agent de Veille Technologique (« Tech Radar »)
Déclarez vos briques approuvées et `watch_queries` dans `resources.yaml` (ou depuis l'UI **Projets & Step 0**). Les agents consultent l'état de l'art via MCP (`resources_list`, `resources_search`, `radar_list`). L'humain lance la veille en lecture seule (`advisory_only: true`) et trie les fiches (`radar_findings`) dans l'onglet **Ressources & Radar** :
```bash
# Lancer un scan Tech Radar (releases suivies + découverte de dépôts émergents, rôle human requis sous OIDC)
curl -X POST http://127.0.0.1:7420/v1/projects/<projet>/radar/scan -H "Content-Type: application/json" -d '{}'
# Consulter le catalogue ou les fiches
curl "http://127.0.0.1:7420/v1/projects/<projet>/resources/search?q=vector"
curl "http://127.0.0.1:7420/v1/projects/<projet>/radar/findings?status=new"
```

### D. Monitoring Prometheus / VictoriaMetrics
Scrapez directement `GET /metrics` (`text/plain; version=0.0.4`) : `trimtab_up`, `trimtab_tasks_total`, `trimtab_waits_open`, `trimtab_inbox_open`, `trimtab_code_files`, `trimtab_code_symbols`, `trimtab_code_edges`, `trimtab_replication_jobs`, `trimtab_repo_sync_status`, `trimtab_qdrant_reachable`, `trimtab_sqlite_db_bytes`, `trimtab_sqlite_wal_bytes`.

### E. Brancher LM Studio ou Ollama + gestion native du cycle de vie VRAM (opt-in)
Trimtab fonctionne intégralement sans LLM (`off`). Pour activer les embeddings Qdrant ou le Conseiller Cognitif / Tech Radar avec un serveur local sur votre machine hôte, renseignez `http://host.docker.internal:1234/v1` (LM Studio) ou `http://host.docker.internal:11434` (Ollama) dans `packs/<projet>/inference.yaml` — ou utilisez le bouton **« Découvrir les modèles »** dans l'UI Web (**Projets & Step 0 → Inférence**) qui liste automatiquement les modèles installés avec leur état `Chargé` / `Disponible`.

Pour éviter les erreurs 400, OOM VRAM ou débordements CPU silencieux lorsqu'un autre modèle occupe la carte graphique, activez explicitement les options opt-in dans `inference.yaml` :
```yaml
auto_manage_models: true   # défaut false (préserve les serveurs partagés)
exclusive_vram: true       # décharge les autres instances actives avant chargement
context_length: 8192       # optionnel (LM Studio context_length / Ollama num_ctx)
flash_attention: true      # optionnel (LM Studio v1)
```
Trimtab pilote alors automatiquement **LM Studio REST API v1** (`/api/v1/models`, `/api/v1/models/unload`, `/api/v1/models/load`) ou **Ollama** (`/api/tags`, `/api/ps`, `keep_alive: 0`) sous verrou async anti-concurrence. Vous pouvez également inspecter et pré-charger un modèle depuis l'API Admin (`GET /v1/admin/projects/{id}/inference/models`, `POST /v1/admin/projects/{id}/inference/sync` rôle `human`) et vérifier la présence de chaque modèle déclaré via `trimtab doctor`.

### F. Visualiseur Graphe AST & Carte Vectorielle V1.4 (UMAP 2D/3D, Bi-Espace, 0 CDN)
Ouvrez **Graphe & Mémoire** dans l'interface Web (aucun CDN externe, moteur instancié **WebGPU / WebGL2** avec repli **Canvas2D** fluide sur 10 000–35 000+ nœuds) :
- **Projection UMAP ↔ PCA (2D & 3D)** en Rust pur avec cache mémoire + SQLite (`vector_manifold_cache`, en-tête `X-Trimtab-Cache: HIT|MISS`) et **morphing animé** entre géométrie globale (PCA) et voisinages cosinus locaux (UMAP k-NN) ;
- **Communautés & Territoires** : détection multi-niveaux **Louvain** (graphe AST et graphe k-NN vectoriel), nommage déterministe **TF-IDF** hors-ligne + enrichissement optionnel par le Conseiller LLM (`POST /v1/projects/{id}/graph/communities/enrich`), enveloppes convexes douces et isolignes de densité KDE ;
- **6 lentilles d'architecture & zoom sémantique** (*Dépôts*, *Communautés*, *Couplage*, *Ponts inter-dépôts*, *Couverture Docs/Tests*, *Îlots isolés*) avec regroupement des liens (*Edge Bundling*), onde d'impact animée (`GET /v1/projects/{id}/graph/blast-radius`), Radar Code ↔ Doc (`GET /v1/projects/{id}/graph/semantic-drift`) et **Télescope Sémantique en direct** (`POST /v1/projects/{id}/vectors/beacon`).

### G. Temps réel natif SSE & Sauvegarde / Restauration atomique (V1.4.1)
- **Temps réel sans F5 ni polling** : `GET /v1/projects/{project_id}/events` (SSE natif Axum, heartbeat 25 s, `X-Accel-Buffering: no`, compatible mode local et OIDC `?access_token=`). L'UI Web ouvre un unique `EventSource` avec debounce 250 ms, reconnexion automatique, gestion `visibilitychange` et pastille **« En direct »**.
- **Sauvegarde à chaud & restauration 100 % sans perte** : sauvegarde atomique SQLite WAL via `VACUUM INTO` vérifiée par `PRAGMA integrity_check` + SHA-256, sauvegarde des packs `/data/packs` et instantané JSON portable (`projects`, `tasks`, `task_evidences`, `user_waits`, `inbox_items`, `audit_events`, `radar_findings`, `data_packs`), via CLI (`trimtab backup` / `trimtab restore`) ou API Admin protégée `human` (`/v1/admin/backup/export`, `/v1/admin/backup/snapshot`, `/v1/admin/backup/restore`).

### H. Studio Design local-first OpenPencil (`ZSeven-W/openpencil` v0.9.x, MIT — V1.6.0)
Trimtab pilote un « Figma local » 100 % Rust pur ([`ZSeven-W/openpencil`](https://github.com/ZSeven-W/openpencil), moteur `wgpu`/`jian-render`, zéro Electron/Node.js, fichiers JSON `.op` versionnables dans Git) derrière une **façade MCP compacte de 9 outils `design_*`** (sans exposer les 170+ outils bruts au contexte LLM) et **sans jamais contourner les portes du protocole**.

#### 1. Installer OpenPencil (optionnel — Trimtab démarre normalement en mode `disabled`)
- **Windows (Scoop ou installeur release GitHub)** :
  ```powershell
  # Via Scoop (binaire desktop + CLI `op`)
  scoop bucket add openpencil https://github.com/ZSeven-W/scoop-bucket
  scoop install openpencil
  # Ou téléchargez l'exécutable Windows signé depuis :
  # https://github.com/ZSeven-W/openpencil/releases/latest
  ```
- **Linux (archive release `.tar.gz` / `.deb` ou AppImage)** :
  Téléchargez les binaires `openpencil-desktop` et `op` depuis [`ZSeven-W/openpencil/releases/latest`](https://github.com/ZSeven-W/openpencil/releases/latest) et placez-les dans votre `PATH` (ex. `~/.local/bin/`).

#### 2. Activer dans un pack projet (`packs/<projet>/design.yaml`)
Copiez `packs/default/design.example.yaml` vers `packs/<projet>/design.yaml` et déclarez `files.design: design.yaml` dans `pack.yaml` :
- **Confinement disque anti-traversal** : chaque fichier `.op`, `.fig`, capture PNG ou export code est strictement confiné dans `workspace_roots` (relatif au pack ou sous `TRIMTAB_DESIGN_ROOT`, défaut `/design` via `TRIMTAB_DESIGN_DIR`).
- **Sécurité par défaut** : `read_only: true` bloque `design_apply`, `design_import_figma`, les écritures disque et les outils `design_call_raw` mutatifs jusqu'à activation explicite (`read_only: false`).
- **Double transport automatique** :
  1. **Live HTTP** (`mcp_url: "auto"` lit `~/.openpencil/.op-mcp-port` et envoie `X-OpenPencil-Token` ; depuis Docker vers l'hôte, utilisez `mcp_url: "http://host.docker.internal:3100/mcp"` + `token_env: "OPENPENCIL_MCP_TOKEN"` avec support `*_FILE`).
  2. **Repli Headless (0 Mo RAM au repos)** : si la GUI est fermée et qu'un `file_path` `.op` est fourni, Trimtab invoque ponctuellement `openpencil-desktop --mcp <path.op>` (stdio JSON-RPC) ou `op import:figma <file.fig> --out <output.op>`.
- **Traçabilité** : passer `task_id` à `design_screenshot` / `design_apply` / `design_export_code` / `design_import_figma` enregistre automatiquement une preuve vérifiée (`record_evidence` avec SHA-256).

#### 3. Mode headless dans l'image Docker (V1.8.0)
L'image embarque **OpenPencil v0.9.1** (`/usr/local/bin/openpencil-desktop` et `/usr/local/bin/op`) : aucun port ouvert, aucun jeton, aucun processus au repos. Chaque appel lance `openpencil-desktop --mcp <fichier.op>` (stdio) sous l'utilisateur `trimtab` (uid 10001).
- **Activation** : bloc « headless en conteneur » de `packs/default/design.example.yaml` (`enabled: true`, `workspace_roots: ["/design/<projet>"]`, `mcp_url: "auto"`, `read_only: true`) et volume monté sur `/design`. En `auto`, l'absence de `~/.openpencil/.op-mcp-port` fait basculer directement en headless, sans essai réseau.
- **Contrôle** : `design_status` renvoie `state: "headless"`, la version détectée et la raison ; `/healthz` (`design.projects[].state`, `version`) et `trimtab doctor` (`projet:headless(ro, openpencil 0.9.1)`) affichent le même mode.
- **Rendu sans GPU ni écran** : `design_screenshot` passe par Mesa llvmpipe (EGL *surfaceless*). Paquets ajoutés au runtime : `libfontconfig1`, `fonts-dejavu-core`, `libegl1`, `libgl1-mesa-dri`.
- **Runtime Debian 13 (trixie)** : les binaires OpenPencil exigent glibc ≥ 2.39.
- **Image sans studio** : `docker build --build-arg WITH_OPENPENCIL=false .` (ni OpenPencil, ni bibliothèques GL).
- **Empreintes vérifiées au build** (`sha256sum -c`, le build échoue en cas d'écart) :

  | Archive (release `v0.9.1`) | SHA-256 |
  |---|---|
  | `openpencil-desktop-linux-x86_64.tar.gz` | `e5d04445a9fc3094083978fb8b5ce8c0f80a127b4ed32af590ca394af5d312a1` |
  | `op-cli-linux-x86_64.tar.gz` | `a7a7b5f8b0a12a1e2a2112fb63b797dc54b0618a0cced88e3fbcff3f60519dff` |

- **Monter de version OpenPencil** :
  1. Télécharger les deux archives de la nouvelle release et calculer leurs empreintes (`sha256sum *.tar.gz`), en les comparant aux sommes publiées par le projet si disponibles.
  2. Mettre à jour `OPENPENCIL_VERSION`, `OPENPENCIL_DESKTOP_SHA256` et `OPENPENCIL_CLI_SHA256` en tête du `Dockerfile` (et ce tableau).
  3. Reconstruire puis vérifier : `docker build --target openpencil-check .` (essai réel `design_list_files`, `design_inspect`, `design_lint`, `design_screenshot` sous l'uid 10001), puis `docker run --rm --entrypoint op <image> --version`.
- **Licence** : MIT, texte copié dans l'image sous `/usr/share/doc/openpencil/` (voir aussi `NOTICE`).

### I. Exécution de commandes distantes Zero Trust (`exec.yaml`, V1.7.0)
L'exécution distante est **désactivée par défaut (`enabled: false`)** tant qu'un fichier `exec.yaml` valide n'est pas présent dans le pack du projet (`packs/<projet>/exec.yaml` ou `/data/packs/<projet>/exec.yaml`, voir le modèle générique `packs/default/exec.example.yaml`) :
- **Transport SSH durci** (`trait ExecTransport`) : clé privée Ed25519 / certificat chargé **exclusivement via `<VAR>_FILE`** en fichier éphémère `0600` sous `/tmp/trimtab-work` (tmpfs), `StrictHostKeyChecking=yes` avec empreinte `known_host_fingerprint` épinglée (`SHA256:...` ou clé publique OpenSSH).
- **Politique à 3 classes** :
  - `read_only` : allowlist déclarative sans métacaractères shell, exécutable directement par un agent sur une `task_id` active détenue par sa session ;
  - `write` (`become: false` hors allowlist) et `privileged` (`become: true` / `sudo -n`, exige `allow_become: true` sur la cible) : ouvrent automatiquement une `user_wait` bloquante avec empreinte `command_sha256` et TTL, et **n'exécutent jamais avant approbation explicite d'un acteur de rôle `human`** (`POST /api/projects/{id}/exec/{run_id}/approve` ou validation dans la Boîte d'attentes / panneau **Exécutions**).
- **Anti-fuite de secrets** : masquage automatique des tokens, clés PEM et variables sensibles sur `stdout`/`stderr` avant persistance SQLite (`64 KiB` max par défaut) et retour MCP (`exec_run`, `exec_status`, `exec_list`).

---

## Commandes CLI utiles (`trimtab.cmd` sous Windows / `docker compose exec -T trimtab trimtab` sous Linux)

```powershell
# Diagnostic, état et validation des packs
.\trimtab.cmd doctor
.\trimtab.cmd status --json
.\trimtab.cmd validate-pack --json

# Pilier 1 : Tâches, Paquet JSON Just-In-Time, Attentes et Inbox
.\trimtab.cmd task create --project default --title "Exemple" --profile standard --json
.\trimtab.cmd task context --project default default-T-0001 --json
.\trimtab.cmd wait resolve --project default default-W-0001 --as-human --note "OK" --json
.\trimtab.cmd inbox add --project default --title "Idée annexe" --json

# Pilier 2 : Graphe AST + Sémantique Qdrant & Multi-vaults Obsidian
.\trimtab.cmd graph reindex --project default --all --json
.\trimtab.cmd graph search --project default token --language rust --path-prefix src/ --json
.\trimtab.cmd graph semantic-search --project default "authentification oidc" --language rust --json
.\trimtab.cmd graph impact --project default calculate_score --depth 2 --json
.\trimtab.cmd memory index-vault --project default --all --json
.\trimtab.cmd memory vault-list --project default --json
.\trimtab.cmd memory vault-read --project default 00-Accueil.md
.\trimtab.cmd memory search --project default "décision architecture" --json

# Pilier 3 : Conseiller cognitif, Catalogue de Ressources & Veille Tech Radar (advisory_only: true)
.\trimtab.cmd advisor triage-inbox --project default --json
.\trimtab.cmd advisor review --project default default-T-0001 --json
.\trimtab.cmd resources list --project default --status adopte --json
.\trimtab.cmd resources search --project default vector --json
.\trimtab.cmd radar list --project default --status new --json
.\trimtab.cmd radar scan --project default --json

# Pilier 4 : Dépôts & Réplication événementielle (worker Tokio auto toutes les 30s)
.\trimtab.cmd repo status --project default --json
.\trimtab.cmd repo sync --project default --repo core --ref-name refs/heads/main --json

# Studio Design local-first OpenPencil (V1.6.0, mode off par défaut)
.\trimtab.cmd design status --project default --json
.\trimtab.cmd design files --project default --json
.\trimtab.cmd design inspect --project default --file ui/home.op --vars --json
.\trimtab.cmd design screenshot --project default --file ui/home.op --node-id root --task-id default-T-0001 --json
.\trimtab.cmd design lint --project default --file ui/home.op --json
.\trimtab.cmd design export-code --project default --file ui/home.op --framework react-tailwind --json
.\trimtab.cmd design import-figma --project default mockup.fig --out imported/mockup.op --json

# Bootstrap agents (AGENTS.md / CLAUDE.md)
.\trimtab.cmd bootstrap --project default --target agents

# Sauvegarde atomique à chaud (bundle VACUUM INTO + JSON + /data/packs) et restauration
.\trimtab.cmd backup --output /data/backups/latest --format bundle --json
.\trimtab.cmd restore --input /data/backups/latest --json
```

---

## Développement, qualité et tests (100 % Docker)

```powershell
docker compose --profile dev run --rm trimtab-dev bash -c "cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test"
```

## Arrêt propre

```powershell
docker compose down
```

---

## Licence, sécurité & contributions

- **Licence (Source-Available / double licence)** : gratuit pour tout usage privé, personnel ou non commercial sous [PolyForm Noncommercial License 1.0.0](LICENSE) ([NOTICE](NOTICE)). Toute utilisation commerciale, professionnelle ou en entreprise requiert une [licence commerciale](COMMERCIAL-LICENSE.md).
- **Sécurité** : consultez [SECURITY.md](SECURITY.md) pour le signalement confidentiel d'une vulnérabilité (ne pas ouvrir d'issue publique).
- **Contributions** : consultez [CONTRIBUTING.md](CONTRIBUTING.md) (normes Docker/Rust strictes et accord de contribution CLA).
