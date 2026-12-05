# Trimtab

**Trimtab** est un moteur multi-projets léger et 100 % dockerisé (Rust + SQLite WAL + Qdrant) qui :
1. **Cadre vos agents IA** (machine à états à portes vérifiées, boîte d'attentes humaine non contournable, Inbox, urgences Push/Pop) ;
2. **Maintient votre graphe de code AST (9 langages)** et la **mémoire vectorielle Qdrant** sans bind-mount de dépôts ;
3. **Réplique vos dépôts multi-forges** (9 providers Git : Forgejo, GitHub, GitLab, Gitea, Codeberg, Bitbucket, Azure DevOps, Gogs, Generic Git) avec garde-fou anti-force-push ;
4. **Fournit un Conseiller Cognitif** en lecture seule (*Catching JiT Tests*, revue avocat du diable, triage Inbox).

> Licence privée — Tous droits réservés (Thibaut CHOPPY). Voir [LICENSE](LICENSE).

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

### Étape 4 — Créer votre premier projet en 10 secondes
```powershell
# Génère `.env`, `packs/mon-projet/` et un guide Zitadel/OpenBao prêt à copier
docker compose exec -T trimtab trimtab init --project mon-projet --dir /tmp/preview
# Ou directement dans votre dossier local via l'image dev :
docker compose --profile dev run --rm trimtab-dev cargo run -- init --project mon-projet
```

Puis rechargez les packs à chaud depuis l'onglet **Administration** de l'UI (ou `POST /v1/admin/packs/reload`).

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
- **Vault documentaire** : montez votre vault via `TRIMTAB_VAULT_DIR=/chemin/vault` (`/vault:ro`), ajoutez `vault_dir: /vault` dans `packs/<projet>/pack.yaml`, puis appelez simplement :
  ```bash
  curl -X POST http://127.0.0.1:7420/v1/projects/<projet>/memory/index-vault -H "Content-Type: application/json" -d '{}'
  ```
- **Qdrant externe déjà déployé** (évite de lancer un second conteneur Qdrant) :
  ```bash
  TRIMTAB_QDRANT_URL=http://qdrant-externe:6333 \
    docker compose --profile external-qdrant up -d trimtab-external-qdrant
  ```
- **Instances isolées sur la même machine** : aucun `container_name` n'est codé en dur ; isolez plusieurs instances avec `docker compose -p trimtab-test -e TRIMTAB_PORT=7421 up -d`.

### C. Ré-indexer un ou tous les dépôts d'un projet
```bash
# Un dépôt déclaré dans repos.yaml (lit clone_url, branch et token_env automatiquement)
curl -X POST http://127.0.0.1:7420/v1/projects/<projet>/graph/reindex \
  -H "Content-Type: application/json" -d '{"repo_id": "core"}'

# Tous les dépôts ayant `codegraph.enabled: true` dans repos.yaml
curl -X POST http://127.0.0.1:7420/v1/projects/<projet>/graph/reindex \
  -H "Content-Type: application/json" -d '{"all": true}'
```

### D. Monitoring Prometheus / VictoriaMetrics
Scrapez directement `GET /metrics` (`text/plain; version=0.0.4`) : `trimtab_up`, `trimtab_tasks_total`, `trimtab_waits_open`, `trimtab_inbox_open`, `trimtab_code_files`, `trimtab_code_symbols`, `trimtab_code_edges`, `trimtab_replication_jobs`, `trimtab_repo_sync_status`, `trimtab_qdrant_reachable`, `trimtab_sqlite_db_bytes`, `trimtab_sqlite_wal_bytes`.

### E. Brancher LM Studio ou Ollama (optionnel)
Trimtab fonctionne intégralement sans LLM (`off`). Pour activer les embeddings Qdrant ou le Conseiller Cognitif avec un serveur local sur votre machine hôte, renseignez `http://host.docker.internal:1234/v1` (LM Studio) ou `http://host.docker.internal:11434` (Ollama) dans `packs/<projet>/inference.yaml`.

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

# Pilier 2 : Graphe AST multi-dépôts & Mémoire Qdrant
.\trimtab.cmd graph reindex --project default --all --json
.\trimtab.cmd graph impact --project default calculate_score --depth 2 --json
.\trimtab.cmd memory index-vault --project default --json
.\trimtab.cmd memory search --project default "décision architecture" --json

# Pilier 3 : Conseiller cognitif en lecture seule (advisory_only: true)
.\trimtab.cmd advisor triage-inbox --project default --json
.\trimtab.cmd advisor review --project default default-T-0001 --json

# Pilier 4 : Dépôts & Réplication événementielle (worker Tokio auto toutes les 30s)
.\trimtab.cmd repo status --project default --json
.\trimtab.cmd repo sync --project default --repo core --ref-name refs/heads/main --json

# Bootstrap agents (AGENTS.md / CLAUDE.md)
.\trimtab.cmd bootstrap --project default --target agents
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
