---
type: ressources
projet: "{{PROJECT_NAME}}"
project_id: "{{PROJECT_ID}}"
---
# Catalogue de Ressources — {{PROJECT_NAME}}

Ce catalogue (`pack/resources.yaml`) recense les bibliothèques, outils, frameworks et références techniques approuvés ou en cours d'évaluation pour **{{PROJECT_NAME}}**.

## Statuts du cycle de vie

- **`adopte`** : standard validé et recommandé aux agents codeurs.
- **`evaluation`** : candidat à l'essai sur un périmètre borné.
- **`radar`** : repéré en veille, à surveiller sans l'introduire en production.
- **`archive`** : remplacé ou abandonné (conservé pour mémoire).

## Consultation par les agents IA

Les agents codeurs interrogent ce catalogue à la demande via MCP :
- `resources_list` : lister par catégorie ou statut (`adopte`, `evaluation`, `radar`).
- `resources_search` : rechercher une brique approuvée avant de proposer une nouvelle dépendance.
