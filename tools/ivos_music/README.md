# Sona · Musique ivOS

Compagnon hors ligne sur Mac. Il utilise la sortie audio du navigateur de l’hôte.
Le noyau ivOS et la machine virtuelle ne participent pas à cette lecture.

Depuis la racine du projet, lancer avec Chrome.

```sh
open -a 'Google Chrome' "$PWD/tools/ivos_music/index.html"
```

- **Lecture** démarre un extrait instrumental original. Les quatre morceaux Studio sont synthétisés à la demande en PCM mono à 24 kHz.
- **Ajouter des titres**, **Ouvrir un dossier** ou déposer des fichiers audio dans la fenêtre. Le premier nouveau titre démarre. La lecture dépend des codecs pris en charge par le navigateur. Les tags MP3 ID3v2.3 et 2.4 simples fournissent artiste, album, titre et pochette intégrée. Sinon le nom du fichier sert de titre.
- **Bibliothèque** affiche toutes les sources. **Mes fichiers** affiche les imports seuls. La recherche ignore accents et majuscules. Cliquer sur un résultat lance la sélection filtrée. **Espace** commande la lecture hors des champs et boutons. **/** ouvre la recherche.
- **Garder une copie locale** avant import conserve les futurs titres dans IndexedDB, dans le profil et le navigateur utilisés, si le stockage est disponible. Cette copie consomme de l’espace et n’est pas chiffrée par Sona. Laissez la case décochée pour les fichiers temporaires. Les favoris et l’historique restent en mémoire pendant la session.
- La croix d’une piste retire le morceau et son éventuelle copie du navigateur. Aucun fichier d’origine n’est modifié. Les morceaux importés sont accessibles au seul navigateur qui les a ouverts. Les formats reconnus par extension peuvent nécessiter un codec indisponible.

## Contrôle reproductible

Dépendances de test uniquement, Chrome et FFmpeg locaux, Node.js et playwright-core. Le navigateur du test utilise un profil jetable et le mode hors ligne.

```sh
npm install --prefix "$PWD/build/iv-browser" --no-fund --no-audit playwright-core@1.56.1
NODE_PATH="$PWD/build/iv-browser/node_modules" SONA_PREVIEW="$PWD/build/iv-sonatest.png" node tools/ivos_music/check.cjs
```

Le test vérifie que l’horloge de lecture avance et que Chrome décode des données audio MP3 et WAV générées pour le test. Il couvre recherche, favoris, piste suivante, déplacement dans le morceau, sourdine, copie locale, suppression, dépôt et largeur d’affichage. La restitution matérielle aux enceintes reste à valider sur l’hôte.

## Ressources

Illustration vectorielle et extraits originaux du Studio ivOS. Ubuntu Sans est redistribuée sans modification selon la [licence Ubuntu](Ubuntu-LICENCE.txt), à partir de la [révision documentée](../../docs/ubuntu-sans.md).
