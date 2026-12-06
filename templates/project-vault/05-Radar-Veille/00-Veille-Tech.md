---
type: radar
projet: "{{PROJECT_NAME}}"
project_id: "{{PROJECT_ID}}"
---
# Radar & Veille Technologique — {{PROJECT_NAME}}

Ce dossier accueille les fiches de veille technologique exportées depuis le **Tech Radar** Trimtab (Pilier 3, strictement `advisory_only: true`).

## Fonctionnement

1. Le moteur de veille vérifie en lecture seule les releases et l'activité récente des dépôts listés dans `pack/resources.yaml`.
2. Il découvre également des projets open-source émergents correspondant à vos `watch_queries` (avec dédoublonnage et filtre anti-bruit).
3. Le Conseiller Cognitif configuré (ou un mode dégradé structuré si l'inférence est en mode `off`) synthétise chaque fiche dans SQLite (`radar_findings`).
4. Depuis l'UI Web Trimtab (**Ressources & Radar**), vous triez chaque découverte en 1 clic :
   - **Promouvoir en ressource** (ajout dans `resources.yaml`),
   - **Créer une tâche** (triage dans Trimtab),
   - **Exporter en Markdown** (dans ce dossier `05-Radar-Veille/`),
   - **Ignorer**.
