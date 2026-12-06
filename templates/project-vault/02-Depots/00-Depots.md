---
type: depots
projet: "{{PROJECT_NAME}}"
project_id: "{{PROJECT_ID}}"
---
# Dépôts Git & Réplication — {{PROJECT_NAME}}

Déclarez vos dépôts dans `pack/repos.yaml` (ou depuis l'UI Web Trimtab).

## Principes Trimtab

- **Accès éphémère (`fetch → travail → clean`)** : aucun bind-mount permanent de dépôt Git requis dans Docker.
- **Graphe de code AST (9 langages)** : activez `codegraph.enabled: true` pour indexer automatiquement les symboles, appelants, impact et tests liés.
- **Multi-forges & réplication local-first** : Forgejo, Gitea, Codeberg, GitLab, GitHub, Bitbucket, Azure DevOps, Gogs et Generic Git. En cas de divergence sur un miroir, aucun force-push automatique n'est effectué : Trimtab ouvre une attente humaine bloquante.

## Inventaire des dépôts

| ID | Rôle | Forge source | Miroir éventuel | Graphe AST |
|---|---|---|---|---|
| *(à renseigner)* | Application principale | `github` / `forgejo` / `gitlab` | — | `enabled: true` |
