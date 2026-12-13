# JerryScript pour ivOS ARM64

Le dépôt contient l’[archive source de JerryScript 3.0.0](https://github.com/jerryscript-project/jerryscript/releases/tag/v3.0.0) obtenue depuis [codeload](https://codeload.github.com/jerryscript-project/jerryscript/tar.gz/refs/tags/v3.0.0). SHA-256 de l’archive inchangée : `4d586d922ba575d95482693a45169ebe6cb539c4b5a0d256a6651a39e47bf0fc`. Distribuer [LICENSE.txt](LICENSE.txt) avec le moteur. Il reprend la licence Apache 2.0 et la notice Sun de la bibliothèque mathématique.

## Compilation et essai

Depuis la racine du dépôt, utiliser la chaîne Rust du projet avec la cible `aarch64-unknown-none-softfloat`, Clang compatible AAPCS64 soft-float et Python avec le filtre d’extraction `data`. Le port a été testé avec Apple Clang 21, Rust 1.95 et Python 3.15.

```sh
python3 -m tools.ivjs.build
python3 -m tools.ivjs.check build/arm64/release/server+lab-shell-insecure/kernel.elf
```

La première commande vérifie l’archive avant extraction, exécute le générateur de sources amont, compile en mode autonome sans FP/SIMD matériel et lie le programme avec libivoire. Elle vérifie les segments ELF statiques W^X et écrit `build/js-port/js` avec un manifeste de provenance. La construction est hors ligne. L’avertissement du générateur sur `memcheck.h` concerne Valgrind, désactivé dans ce profil.

La seconde commande demande une image **déjà construite** de laboratoire. Elle lance une VM jetable avec le harnais de test existant sur la boucle locale, un disque temporaire et des données synthétiques. Elle n’installe rien dans une session de bureau. Ce profil serveur de test possède une console en clair avec compte partagé.

## Contrat d’exécution

Le binaire utilisateur évalue uniquement une entrée UTF-8 passée explicitement sur son entrée standard. Il écrit la valeur de la dernière expression sur la sortie standard et les exceptions sur la sortie d’erreur. Un exemple pour un terminal où la commande est installée :

```sh
echo '[1,2,3].map(x=>x**2).join(",")' | js
js < test.js
```

- Limites de 8 192 octets en entrée et de 4 096 octets pour le résultat, avec un saut de ligne en plus. La pile de l’ELF fait 64 Kio, le moteur contrôle sa consommation à 32 Kio. Le tas interne du moteur utilise sa configuration de 512 Kio.
- Chaque invocation crée un contexte séparé. Le lanceur ferme les capacités de dossiers, de volume et d’arguments avant de lire la source. La commande js ne fournit aucun DOM. La commande web charge le modèle de document minimal de tools/ivjs/document.js. Les deux modes excluent Node.js, les modules et le réseau. La file de tâches asynchrones n’est pas drainée. L’heure civile n’est pas exposée et `Date.now()` rend NaN.
- Le rappel d’arrêt du moteur est interrogé à intervalle 100. Au 1 024e appel le processus sort avec le code 124. Cette mesure protège notamment des boucles JavaScript simples, sans fournir de limite de temps générale sur les appels C. Réserver aux essais de scripts locaux de confiance. Aucun script de page n’est lancé du seul fait d’ouvrir un aperçu.
- Le test invité couvre un fichier, une fonction fléchée, des calculs à virgule flottante, l’absence des interfaces externes, une erreur de syntaxe, une boucle infinie, une entrée trop longue et la commande suivante. Ces résultats ne constituent pas une certification ECMAScript.

Les vérifications ci-dessus ont été effectuées dans QEMU ARM64.

## Document local expérimental

Le mode explicite `web` transmet une chaîne de source au [module document](../../tools/ivjs/document.js) dans un processus distinct. L’ouverture de l’aperçu reste passive. Le module construit un arbre simplifié, puis traite les scripts classiques en ligne dans leur ordre d’apparition. Les mutations de texte, d’attributs et de styles sont sérialisées pour le lecteur HTML d’ivOS. La sortie est destinée à ce lecteur local uniquement. Les gestionnaires d’événements et attributs de chargement ne sont pas exécutés. Le lecteur n’offre ni navigation interactive ni boucle d’événements.

Le sélecteur accepte une balise, un identifiant, une classe ou la combinaison d’une balise et d’un de ces deux derniers. L’analyse des balises et des entités reste partielle. La profondeur est bornée et un garde-fou du moteur limite le temps passé dans les boucles JavaScript. Les tests du module emploient des données prédéfinies dans des contextes distincts avec `node --test tests/ivjs_document.cjs`.

Le port de validation a reproduit une assertion de libération mémoire après certains scripts définissant une classe. Le module utilise des prototypes et cinq cas de test avec le moteur ARM64 ont rendu le document attendu et un code de sortie nul.

Le port final quitte le processus juste après l’écriture du résultat. Le noyau récupère le tas entier à la sortie. Ce choix suppose une seule évaluation par processus et devra être réexaminé pour des documents persistants. La taille du résultat provient de `jerry_string_size` car la conversion CESU-8 vers UTF-8 de cette version tronque le compteur retourné à huit bits. La suite ARM64 contient un test de 320 octets accentués et un autre qui instancie une classe.
