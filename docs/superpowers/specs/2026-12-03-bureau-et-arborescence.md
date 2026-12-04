# Bureau et arborescence d’Ivoire OS

Décision du 3 décembre 2026. Une fois connecté, l’utilisateur arrive sur le bureau. Le Dock donne accès à Classeur, Recherche, Réglages et Bac. Classeur s’ouvre dans le dossier personnel. La recherche reste locale et le Bac conserve le chemin d’origine jusqu’à la restauration ou la suppression confirmée.

## Organisation retenue

| Repère dans Classeur | Identité et rôle prévus |
| --- | --- |
| Personnel | Racine propre au compte. Le chemin cible est `/home/<compte>`. |
| Documents, Téléchargements | Dossiers connus du système. Les applications demandent leur emplacement par identifiant. Le libellé suit la langue du bureau. Les noms que l’utilisateur donne à ses propres dossiers sont conservés. |
| Applications | Catalogue des applications installées. `/apps` est le chemin prévu pour les paquets. Les données personnelles d’une application ont un emplacement distinct de son programme. |
| Volumes | Accès aux supports montés dans un arbre unique, sous `/volumes`. Le nom visible est celui du volume. Une identité de montage distincte permet d’afficher deux supports portant le même nom. |
| Bac | Entrée du Dock pour les éléments supprimés. La restauration conserve le contenu et détecte une collision au chemin d’origine. |

La racine technique `/` reste accessible aux outils d’administration selon les droits. Ni la visibilité d’un raccourci ni un nom de dossier ne confèrent de droits de lecture. L’index de recherche ne doit couvrir que les emplacements autorisés.

## État de la première VM ARM64

Le compte local unique utilise actuellement `/home`. Le Classeur parcourt ses vrais fichiers et permet un aperçu de texte. Les entrées applications accessibles dans le Dock sont intégrées au bureau. Les dossiers connus traduits avec identité indépendante, la barre latérale Personnel / Applications / Volumes, l’automontage de supports et la migration vers une racine pour chaque compte sont des étapes à réaliser. Une migration devra préserver les données existantes, y compris les chemins d’origine enregistrés dans le Bac.

## Références de conception

- Apple décrit la présentation des dossiers par Finder et la distinction entre données personnelles, applications et ressources système. [File System Basics](https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/FileSystemProgrammingGuide/FileSystemOverview/FileSystemOverview.html)
- Microsoft documente l’accès aux dossiers connus par identifiant et leur redirection. [Known Folders](https://learn.microsoft.com/en-us/windows/win32/shell/known-folders)
- freedesktop.org décrit la découverte des dossiers personnels et la localisation de leur nom. [xdg-user-dirs](https://www.freedesktop.org/wiki/Software/xdg-user-dirs/)
