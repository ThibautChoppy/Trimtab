# Trimtab

Moteur multi-projets de protocole déterministe, gestionnaire de graphe de code (SQLite WAL + Qdrant) et synchronisateur de dépôts multi-forges, conçu pour un workflow **100 % Docker Desktop** sans bind-mount de dépôts locaux.

> Licence privée — Tous droits réservés (Thibaut CHOPPY). Voir [LICENSE](LICENSE).

## Démarrage rapide (Docker Desktop)

```powershell
# Démarrer Trimtab (image minimale) + Qdrant
docker compose up -d --build

# Vérifier l'état de santé
curl http://127.0.0.1:7420/healthz
```

## Utilisation CLI sous Windows (`trimtab.cmd`)

Le micro-wrapper `trimtab.cmd` exécute `trimtab` directement dans le conteneur actif (`docker compose exec -T`), sans toolchain Rust locale :

```powershell
.\trimtab.cmd validate-pack --json
.\trimtab.cmd status --json
```

## Développement, qualité et tests (100 % Docker)

Le service `trimtab-dev` (profil `dev`) conserve les caches Cargo en volumes (`cargo_registry`, `cargo_target`) :

```powershell
# Formatage
docker compose --profile dev run --rm trimtab-dev cargo fmt --check

# Clippy zéro avertissement
docker compose --profile dev run --rm trimtab-dev cargo clippy --all-targets -- -D warnings

# Tests unitaires et d'intégration
docker compose --profile dev run --rm trimtab-dev cargo test
```

## Multi-projets et secrets `*_FILE`

- Placez un dossier par projet sous `packs/<project_id>/pack.yaml` (ou montez un répertoire via `TRIMTAB_PACKS_DIR`).
- Chaque projet dispose de son propre préfixe Qdrant (`trimtab_<project_id>`).
- Tout secret accepte la variante `<VAR>_FILE` (compatible Docker secrets et OpenBao) en priorité sur `<VAR>`.

## Arrêt propre

```powershell
docker compose down
```
