# ivOS · Premier démarrage et bureau Navi

Le lanceur Mac demande le plein écran à QEMU Cocoa et conserve les proportions de l’écran virtuel. Des bandes peuvent rester sur un moniteur d’un autre format. Les raccourcis d’ivOS s’utilisent avec le clavier de la VM.

## Première ouverture

L’écriture manuscrite de « Bonjour » et « Hello » apparaît à la première configuration. Un clic passe l’animation. Choisissez le français ou l’anglais, puis FR AZERTY ou US QWERTY. Les flèches permettent de sélectionner une option. Entrée valide chaque étape et Échap revient en arrière.

1. Choisissez un identifiant local sans espace et un mot de passe de 12 caractères minimum.
2. Répétez le mot de passe. Pour ajouter un PIN de 6 à 12 chiffres, entrez-le deux fois. Pour passer, laissez le champ vide et appuyez sur Entrée.
3. Sélectionnez un des six avatars et confirmez la création du compte sur le dernier écran.

Le PIN est proposé par défaut. Cliquez sur **Mot de passe** ou appuyez sur **Tab** pour changer de méthode. Après cinq tentatives de PIN valides en longueur mais erronées, le mot de passe devient obligatoire, même après redémarrage. Une connexion réussie remet le compteur à zéro. Le changement de méthode efface les deux saisies.

Les comptes IVACCT1 et IVACCT2 sans code gardent leur mot de passe. Sur les anciens comptes IVACCT2 avec PIN, la première connexion vérifie encore les deux secrets ensemble. Elle convertit le compte en IVACCT3 après succès. Les deux vérificateurs PBKDF2-HMAC-SHA256 à 600 000 tours ont chacun un sel aléatoire de 16 octets. Le profil et le nom sont conservés. Un ancien noyau ne sait pas lire le format converti.

**Limite de sécurité** — Le volume reste en clair. Les tentatives sont limitées dans l’interface. Une personne disposant d’une copie de l’image du disque peut contourner ce compteur hors ligne. En l’absence de stockage matériel protégé, un PIN court offre moins de résistance qu’un mot de passe long.

## Bureau

La barre de menus suit la fenêtre active. Le menu **ivOS** ouvre les réglages, l’activité ou le verrouillage. Dans Navi, **Affichage** change de vue. Dans le terminal, **Shell** affiche les commandes et **Édition** complète une commande ou recherche dans l’historique. **Fenêtre** permet de choisir une disposition ou de basculer entre la taille normale et la taille maximale. En plein écran, approchez le bord supérieur pour retrouver les menus.

Le dock reste visible sur le bureau et lorsque les fenêtres laissent assez de place en bas. Il se range pendant le déplacement ou si la zone est occupée. Depuis le bord inférieur, la partie droite rappelle les indicateurs et l’horloge, le reste rappelle les applications. Le pointeur peut ensuite remonter de 94 points sans fermer le volet actif.

| Action | Commande |
| --- | --- |
| Afficher le Dock quand une fenêtre le masque | Amener la souris au bord inférieur |
| Aperçu dans Navi, puis fermeture | Espace |
| Parcourir les aperçus | Flèches gauche et droite |
| Retrouver le dernier élément envoyé dans Reprise | Ctrl+Z dans Navi ou Reprise |
| Rechercher un nom ou plusieurs fragments du chemin | F4 |
| Afficher Navi et le Terminal côte à côte | Ctrl+Maj+T |
| Ouvrir le Terminal, rappeler une commande | Ctrl+T puis flèche haut ou bas |
| Changer de fenêtre | Alt+Tab ou Alt+Maj+Tab |
| Ranger à gauche, à droite ou agrandir | Ctrl+gauche, Ctrl+droite ou Ctrl+Entrée |

Navi reste visible sous la fenêtre Aperçu. Faites glisser sa barre de titre pour la déplacer indépendamment. Espace ou Échap referme l’aperçu. Le clic droit sur Navi dans le Dock donne accès à **Avec le Terminal**. Les durées cibles sont de 175 ms pour le zoom d’ouverture et de fermeture, 135 ms pour les fondus de navigation et 260 ms pour la réduction courbe vers la vignette ou sa restauration. Relâcher le bouton laisse finir le mouvement. Une nouvelle commande peut l’interrompre. L’agrandissement et la restauration visent 220 ms. Au-delà de 1,7 million de pixels, le redimensionnement utilise une copie réduite pendant le mouvement, puis restitue le rendu natif.

La recherche porte sur les noms et les chemins du dossier personnel. Elle ignore la casse et les principaux accents français, privilégie les correspondances exactes et exclut Reprise. Elle ne lit pas le contenu des documents. La restauration refuse d’écraser un fichier existant.

Dans **Réglages → Affichage**, les quatre palettes et l’animation s’appliquent dès la sélection. La scène animée est suspendue quand une fenêtre recouvre le bureau. Sur la VM VirtIO GPU 3×, l’échelle 100, 120 ou 150 % et la sortie 2400 × 1440, 2000 × 1200 ou 1600 × 960 s’appliquent au redémarrage. Le mode 3× désigne le profil de la VM. Le rendu des glyphes est en densité 2×. La composition reste logicielle avec transferts VirtIO GPU 2D. La cadence physique dépend de l’hôte et du moniteur. Aucun mode 240 Hz n’a été certifié.

## Espaces et gestes

Les trois points près d’Apps et Ctrl+Alt+← ou → permettent de changer de bureau. Chaque application dispose d’une fenêtre. L’ouvrir depuis un autre bureau la déplace vers celui-ci. Une fenêtre réduite garde sa vignette sur son bureau. Le survol des fichiers, des emplacements et des résultats reste indépendant de la sélection au clavier.

Les événements de molette font défiler la fenêtre active sous le pointeur. Dans QEMU Cocoa, le mouvement à deux doigts dépend de la conversion en crans par l’hôte. Le pilote sait reconnaître trois doigts sur un périphérique VirtIO multitouch de type B. La tablette virtuelle standard de QEMU sur Mac ne fournit pas les contacts séparés. Les gestes réservés par macOS continuent donc de piloter le Mac.

## Applications et notifications dans ivOS

**Apps** accepte directement la saisie. **F4** ouvre également la recherche. Dans le Terminal, essayez `cd do` puis Tab, Entrée et `pwd`. La touche Tab complète un nom unique ou liste les choix possibles.

Le shell natif affiche le compte et le nom du dossier devant chaque commande. Le symbole `~` représente `/home`. Utilisez `pwd` pour le chemin complet, `cd -` pour revenir et `aide` pour les raccourcis. Ctrl+R rappelle les commandes contenant le texte saisi, Ctrl+C interrompt un traitement si aucun texte n’est sélectionné et Ctrl+D ferme une invite vide. Ctrl+L efface la sortie. Les flèches permettent aussi de modifier la ligne au milieu du texte.

```sh
v=bonjour
echo "$v" | wc > compte.txt
cat < compte.txt
mkdir exemple && cp compte.txt exemple/copie.txt
```

La session réutilise l’analyseur ivOS et lance les programmes autorisés en mode utilisateur. Elle conserve 128 commandes en mémoire, limite la saisie à 192 octets et exécute au plus six étapes par pipeline. Les redirections restent confinées au dossier personnel. Le terminal ne fournit ni PTY ni gestion des tâches en arrière-plan de zsh. La sortie des processus est collectée jusqu’à leur fin, avec un tampon plafonné à 64 Kio.

**Sona** utilise la fenêtre d’aperçu native. Sélectionnez un WAV dans Navi, puis appuyez sur Espace. La touche P suspend et reprend un flux PCM en cours. Le raccourci Sona ouvre le premier WAV à la racine du dossier personnel si aucun aperçu audio n’est chargé. Pour désactiver la sortie sonore QEMU sur Mac, réglez `audio` sur `false` dans `machine.json` une fois la VM éteinte. Les prototypes de lecteur Web et de navigateur Chromium sur Mac restent séparés. Le lanceur ivOS ne les appelle plus.

Cliquez sur l’heure pour consulter les 24 derniers événements de la session, notamment la connexion, les transferts, les captures et les actions dans Reprise. La molette parcourt les notifications. La croix d’une ligne l’efface et **Tout effacer** vide la liste. **Réglages rapides** donne accès aux commandes de session. Le verrouillage efface cet historique.

Sur Mac Apple Silicon, `python3 -m tools.desktop_hvf` lance le profil expérimental dans une VM séparée. Le processeur hôte exécute le code ARM64, les interruptions GICv2 sont émulées et le rendu reste logiciel. Les deux lanceurs habituels conservent TCG.

## Import de démonstration

Utiliser un nouveau dossier privé, des fichiers de confiance et FFmpeg avec ffprobe sur le Mac. La création du disque refuse d’écraser un volume existant. La commande suivante ajoute des exemples choisis avant le premier lancement.

```sh
python3 -m tools.media_preview build/exemple/data.img photo.jpg extrait.mov chanson.m4a page.html
python3 -m tools.desktop --graphics virtio-gpu --scale 3 --install build/exemple
python3 -B build/exemple/desktop_launcher.py
```

Le volume IVIM conserve les originaux dans `/home` et les aperçus IVP1 en RGB565 dans `/previews`, classés par SHA-256 du contenu. Les originaux doivent tenir dans 1 Mio chacun. Les données, caches compris, doivent tenir dans le volume utile de 4 Mio et dans une génération du journal. **Le cache visuel peut survivre à la suppression d’un original.** Éviter les documents confidentiels sur ces disques de test.

- MOV et MP4 donnent un extrait muet des deux premières secondes, à quatre images par seconde.
- WAV, WAVE, MP3 et M4A donnent une forme d’onde calculée sur les trente premières secondes au plus. Pour le WAV PCM 8 ou 16 bits mono ou stéréo pris en charge, Espace déclenche aussi la lecture via VirtIO Sound. La fermeture de l’aperçu ou le verrouillage arrête cette lecture. Les autres formats audio restent visuels dans la VM.
- AVIF, PNG, JPEG, JPG et WebP donnent une image fixe. Le format RAW désigne ici des pixels bruts avec dimensions et format explicites, par exemple `--raw-size 320x240 --raw-format rgb24`. Les formats de capteur propriétaires ne sont pas couverts.
- Dans Navi, Espace sur un fichier HTML ouvre une fenêtre de lecture. Le processus ivweb traite les blocs, les titres, les listes, les couleurs et les alignements simples. Les styles intégrés et les sélecteurs de balise, classe ou identifiant sont pris en charge dans la limite de 32 règles et de 4 Kio de source. Les scripts restent inactifs. Un fichier .js s’ouvre comme texte.

Le Mac effectue le décodage au moment de l’import. Un fichier multimédia créé directement dans la VM sans cache ne bénéficie pas de ce décodage. Les codecs disponibles dépendent de la construction locale de FFmpeg.

## Essayer ivWeb

Depuis la racine du dépôt, avec les [outils de compilation JavaScript](../third_party/jerryscript/IVOIRE.md) et QEMU installés, utiliser un dossier de démonstration neuf. La première commande crée un disque de test et refuse de remplacer un disque existant.

```sh
python3 -m tools.media_preview build/demo-web/data.img docs/examples/page.html
python3 -m tools.desktop --graphics virtio-gpu --scale 3 --install build/demo-web
python3 -B build/demo-web/desktop_launcher.py
```

Créer le compte de test, ouvrir Navi et sélectionner `page.html`. Comparer le résultat obtenu avec Espace à celui de `web page.html` dans le Terminal.

## Terminal et documents locaux

`top` affiche l’activité et se ferme avec `q`. `clear`, `/clear` et Ctrl+L effacent l’écran.

Le [document de démonstration](examples/page.html) affiche « Mode aperçu » dans Navi et calcule 6 × 7 avec la commande web. Pour des fichiers locaux de confiance uniquement, ouvrir le Terminal avec Ctrl+T et essayer séparément les commandes suivantes.

```sh
echo 2+3 | js
js test.js
web page.html
web page.html > resultat.html
```

`web` lance JerryScript dans un processus utilisateur à usage unique. Il exécute les scripts intégrés sur un arbre simplifié après la lecture du document. Le programme peut modifier le texte et le style avec `document.querySelector` ou `getElementById`. Le résultat sérialisé est envoyé à ivweb si le Terminal reste au premier plan, ou écrit dans le fichier indiqué en cas de redirection. Chaque processus prend fin après son travail et le noyau récupère son espace mémoire. Limites de 8 Kio en entrée pour le moteur JavaScript et 4 Kio pour le résultat. Aucune navigation réseau, ressource externe, boucle d’événements de navigateur ou mise en page flex/grid. La comparaison des performances à Chromium reste à faire sur un corpus commun avec vérification du rendu.

La validation s’appuie sur les tests Rust du rendu, les tests du DOM et les essais invités QEMU ARM64. Les scripts restent séparés de l’aperçu passif.

## Décisions techniques et vérification

Le noyau ARM64 démarre à 0x40080000. La fenêtre initiale protégée se termine à 0x40400000. Les 512 Kio de début laissent donc 3,5 Mio à l’image, écriture statique et BSS compris. Cette contrainte de pagination est indépendante des 512 Mio de RAM de la VM et des quotas du volume. Le bureau utilise LTO et ne lie que les atlas utiles à sa densité. Les médias sont placés sur le volume.

Le profil bureau donne au service d’entrée et d’affichage un passage en tête de file lorsqu’il quitte le sommeil et que des tâches attendent. Le crédit revient après le passage d’une autre tâche active sur le cœur 0. Une interruption répétée ne renouvelle pas ce crédit. Tâches indique les états et les réveils des deux services internes d’entrée et de réseau.

Le pilote VirtIO GPU 2D regroupe les transferts et publications d’une image avant de notifier le périphérique. Les mesures de `VIRTIO_GPU_LAST_CURSOR_MICROS` décrivent la durée dans le pilote invité. Elles excluent le délai du moniteur. Le rendu logiciel reste actif.

Les contrôles indépendants portent sur le vérificateur PBKDF2, les captures QEMU, la persistance des préférences et l’import IVIM.

```sh
python3 -m unittest tests.test_desktop_web
node --test tests/ivjs_document.cjs
python3 -m unittest tests.test_media_preview tests.test_desktop_previews tests.test_desktop_display tests.test_desktop_shake
python3 -m unittest tests.test_desktop_auth tests.test_desktop_onboarding tests.test_desktop_pin_migration tests.test_desktop_session
python3 -m unittest tests.test_desktop_audio tests.test_desktop_scroll tests.test_desktop_spaces tests.test_dock_motion tests.test_desktop_shell tests.test_desktop_terminal tests.test_desktop_settings
rustc --edition=2024 --test kernel/src/multitouch.rs -o build/iv-touch && build/iv-touch
rustc --edition=2024 --test kernel/src/tmpfs.rs -o build/iv-fstest && build/iv-fstest
```
