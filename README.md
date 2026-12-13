# ivOS

**ivOS repose sur son propre noyau, développé spécifiquement pour le projet, sans prendre pour base un noyau existant comme Linux, XNU (macOS) ou Windows NT.** Écrit principalement en Rust, avec de l’assembleur pour le démarrage et les transitions du processeur, ce noyau fournit sa propre gestion de la mémoire, son ordonnanceur et ses appels système. Il est commun au serveur et au bureau ARM64. Le projet développe également des ports PC x86 et x86-64. [Sources du noyau](kernel/src)

## Nouveautés du bureau ARM64

**Navi et ivWeb.** Dans Navi, sélectionnez un fichier HTML et appuyez sur **Espace** pour le lire sans exécuter ses scripts. Pour un document local de confiance, ouvrez le Terminal avec **Ctrl+T** et tapez `web page.html`. Le script modifie le titre et calcule 6 × 7 dans la machine virtuelle. Le résultat apparaît dans une fenêtre séparée.

![Capture QEMU du bureau ivOS avec le Terminal et la page de démonstration affichant 42](docs/examples/ivweb.png)

Le lecteur HTML et CSS est écrit en Rust. La commande `web` utilise [JerryScript 3.0.0](third_party/jerryscript/IVOIRE.md) pour modifier une représentation simplifiée du document avant le rendu. Les deux étapes utilisent des processus utilisateur distincts. Cette première version couvre de petits fichiers locaux, sans navigation Internet, mise en page Flexbox ou Grid, ni interaction continue après le rendu.

**Bureau et Terminal.** La barre de menus suit la fenêtre active. Le Dock se masque selon l’espace disponible. Le Terminal propose la complétion avec Tab, les tubes et les redirections. Essayez `top` pour suivre l’activité, puis `q` pour revenir à l’invite.

[Essayer la démonstration ivWeb](docs/bureau-navi.md#essayer-ivweb) · [Lire le fichier HTML](docs/examples/page.html) · [Voir le test ARM64](tests/test_desktop_web.py)

## Démarrer le bureau

Un client MCP local peut observer la VM et piloter son bureau. [Configuration du pont ivOS](docs/mcp.md)

[Premier démarrage, réglages et aperçus multimédias](docs/bureau-navi.md)

Le bureau ARM64 se lance avec `python3 -m tools.desktop`. La VM de bureau reçoit 512 Mio de RAM. Sur Mac, le rendu par défaut est de 2400 × 1440 pixels pour un bureau de 1200 × 720 unités logiques. Chaque unité occupe deux pixels sur chaque axe. L’affichage suit la taille de la fenêtre en conservant ses proportions. L’option `--scale 2` choisit 1600 × 960 et `--scale 1` choisit 800 × 480. Pendant le démarrage, Maj ouvre les options de secours. F4 choisit le mode sans échec hors ligne, F5 active le réseau et F6 ouvre le terminal de réparation. Pour lancer directement le terminal série d’une VM installée, utilisez `python3 desktop_launcher.py --terminal` depuis son dossier.

Après connexion, Super+Maj+4 (ou Ctrl+Maj+4 dans la VM) active le réticule. Glissez pour enregistrer les pixels sélectionnés dans un fichier `Capture-001.png` du dossier personnel. Échap annule la sélection. F4 ouvre la recherche, Ctrl+T le terminal local, Ctrl+Maj+Échap le gestionnaire des tâches et Super+V l’historique du presse-papiers. Dans Navi, le bouton + ouvre un onglet dans le dossier choisi. Lorsqu’une fenêtre est ouverte, amenez le pointeur au bord inférieur, au centre pour le dock des applications ou à droite pour les indicateurs système. Le SDK comprend des exemples C pour applications `.ivo` et bibliothèques `.ivlib`. [Kit de développement](sdk/README.md) · [Galerie des icônes du bureau](docs/design/icones/index.html)

Le bureau garde les fenêtres ouvertes quand une autre application passe devant. Cliquez sur une fenêtre visible pour lui donner le focus, ou utilisez Alt+Tab. Sa barre de titre permet de la déplacer. Le bouton **Organiser** propose deux moitiés et quatre quarts d’écran. Les boutons voisins permettent de réduire, agrandir ou fermer la fenêtre. Une fenêtre réduite se retrouve au-dessus du dock avec son titre. Ctrl+M réduit, Ctrl+Entrée agrandit ou restaure, Ctrl+Gauche et Ctrl+Droite placent la fenêtre sur une moitié. [Parcours multifenêtre sous QEMU](tests/test_desktop_windows.py)

Les deux docks restent visibles sur le bureau libre. Dès qu’une fenêtre s’ouvre, descendez le pointeur au bord inférieur sous les applications ou sous les indicateurs système à droite pour révéler le dock correspondant. Il reste accessible pendant le survol et tant que son panneau est ouvert. [Test des docks dans QEMU](tests/test_desktop_docks.py)

Survolez les indicateurs système puis suivez le bouton qui se détache à gauche pour ouvrir le Gestionnaire des tâches. Vous pouvez aussi toucher le dock puis **Gestionnaire des tâches**, ou utiliser **Ctrl+Maj+A**, puis **T**. Le panneau distingue Ethernet, Wi-Fi et batterie. Les cartes virtuelles actuelles fournissent la télémétrie Ethernet ; Wi-Fi et batterie y apparaissent indisponibles. [Test du dock système dans QEMU](tests/test_desktop_system_drop.py)


## 1. Les atouts d’ivOS

- **Des droits précis pour chaque service.** Le serveur d’écho peut recevoir et renvoyer des messages. Au démarrage, il reçoit une capacité réseau, tandis que `init` garde l’accès à la racine des fichiers. Cette répartition se lit dans le code et le noyau la fait respecter à chaque accès. [Droits transmis par init](user/src/bin/init.rs) · [Contrôle dans le noyau](kernel/src/caps.rs)
- **Une reprise après coupure éprouvée.** Le stockage natif conserve deux générations du volume. Lors de cinq arrêts forcés à des étapes différentes d’une sauvegarde, le noyau a retrouvé une génération complète au redémarrage. [Essais de coupure](tests/test_persist_cut.py)
- **Une réponse réseau plus rapide après une pause.** Sur la même VM ARM64, pour un écho TCP de 32 octets après 25 ms de repos, le réveil par interruption a ramené le délai au 95ᵉ percentile de **19,09 à 4,20 ms**, sur 320 mesures par version d’ivOS. [Mesures avant et après](results/bench/2026-12-01-premier-paquet.json)
- **Un bureau bilingue qui retrouve les fichiers et les restaure.** Depuis le Dock, on peut taper `telechargements` pour retrouver `Téléchargements`, ou remettre un fichier de Reprise à sa place après avoir redémarré. Ces fonctions tournent dans la VM ARM64, avec une session locale en français ou en anglais. [Recherche de fichiers](kernel/src/desktop_files.rs) · [Parcours du bureau testé dans QEMU](tests/test_desktop_session.py)

![Bureau ARM64 d’ivOS, avec le Dock et ses quatre icônes en bas de l’écran.](docs/rapport/bureau.png)

**Du matériel virtuel aux applications.** Le noyau démarre sur les PC émulés 32 et 64 bits, où le banc contrôle les protections mémoire et la détection de la carte Ethernet. Sur le Raspberry Pi 4 B émulé, ivOS affiche aussi son bureau et reçoit les premières entrées USB. [Protections PC](docs/superpowers/specs/2026-12-01-pc-demarrage-protections.md) · [Port Raspberry Pi](kernel/src/platform/raspi4)

[Lire ou imprimer le rapport technique du 4 décembre 2026 en huit pages (PDF)](docs/rapport/ivoire-os.pdf)

## 2. Quatre noyaux, quatre points de départ

**Où s’exécute le code ?** Dans la VM ARM64, `cat` et le serveur d’écho sont des programmes utilisateur (**EL0**). Ils voient les adresses virtuelles de leur propre processus. L’ordonnanceur, la mémoire, le système de fichiers, les pilotes et le bureau expérimental s’exécutent avec les privilèges du noyau (**EL1**). Une instruction d’appel système permet à un programme de franchir cette frontière. Une interruption permet aussi à un périphérique de faire intervenir le noyau pendant qu’un programme tourne. [Table des appels système](docs/abi/syscalls-v1.md) · [Vecteurs d’exception ARM64](kernel/src/arch/aarch64/vectors.S)

| Noyau | Comment il organise ce travail | Conséquence pour ivOS |
|---|---|---|
| **XNU**, utilisé par macOS | Apple associe Mach, des composants BSD et I/O Kit. On retrouve dans son arbre source des sous-systèmes distincts pour les primitives Mach, les services BSD et l’interface des pilotes. | Savoir lire un Mach-O constitue une première étape. Une application Mac ordinaire attend également des bibliothèques, un chargeur dynamique et des frameworks. |
| **Windows NT** | L’exécutif fournit notamment les gestionnaires d’objets, de mémoire, de processus et d’entrées-sorties. Un processus utilisateur dispose d’un espace virtuel et d’une table de handles privés. | Le format PE décrit comment disposer un programme en mémoire. Une application Win32 attend aussi les API qui donnent un sens à ses appels. |
| **Linux** | Le VFS présente aux programmes une interface commune à plusieurs systèmes de fichiers. Les pilotes et services du noyau peuvent être intégrés à la compilation ou fournis par des modules selon la configuration. | Ivoire possède son propre VFS. Pour l’instant, les lecteurs FAT, exFAT et NTFS inspectent des volumes selon un périmètre borné. |
| **ivOS** | Le cœur ARM64 est écrit en Rust avec des entrées en assembleur. Une ABI propre relie les programmes ELF aux services du noyau. Des capacités portent les droits sur les objets. | Une petite équipe peut suivre un appel du programme jusqu’au périphérique. Chaque nouvelle API ou famille de matériel demande encore une implémentation et des essais. |

![Architecture ARM64. Les processus utilisateur passent par les appels système et les capacités avant d’atteindre les services et pilotes du noyau.](docs/rapport/architecture.svg)

La pile IP embarque **smoltcp** et le profil SSH emploie une adaptation de **Sunset**. Une erreur dans le rendu du bureau peut donc affecter le noyau, alors qu’une faute mémoire d’un programme EL0 peut être traitée en terminant ce processus. [XNU, sources Apple](https://github.com/apple-oss-distributions/xnu) · [Exécutif Windows](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/windows-kernel-mode-executive-support-library) · [Modes et handles Windows](https://learn.microsoft.com/en-us/windows-hardware/drivers/gettingstarted/user-mode-and-kernel-mode) · [VFS Linux](https://docs.kernel.org/filesystems/vfs.html) · [Modules Linux](https://docs.kernel.org/kbuild/modules.html) · [ABI Ivoire](docs/abi/syscalls-v1.md)

## 3. Comment init devient un processus

Le compilateur Rust tourne sur la machine de développement. QEMU charge l’image binaire produite. Sur la cible ARM64 `virt`, l’entrée en assembleur efface la zone des variables initialisées à zéro, installe les premières tables de traduction mémoire, active la MMU et prépare les piles ainsi que les vecteurs d’exception. Elle saute ensuite à `rust_kernel_main`. La MMU traduit ensuite les adresses utilisées par ce code en adresses physiques de la machine. [Entrée assembleur](kernel/src/arch/aarch64/boot.S) · [Entrée Rust](kernel/src/main.rs)

![Trois chemins de démarrage. La machine ARM64 virtuelle atteint init, le modèle Raspberry Pi atteint son profil carte, et les PC passent leurs vérifications dans les deux modes.](docs/rapport/boot.svg)

1. **Retrouver le programme.** Le profil serveur initialise le système de fichiers, démarre l’horloge de l’ordonnanceur et crée la tâche réseau `netd`. Dans le profil ordinaire, il cherche `bin/init` depuis la racine et lit son image ELF en mémoire. [Démarrage du serveur](kernel/src/server.rs)
2. **Lui donner une mémoire privée.** Le chargeur valide l’ELF et son point d’entrée. Pour chaque segment, il alloue des pages à zéro, copie les octets présents dans le fichier et applique les droits du segment. Le code devient lisible et exécutable, les données modifiables et la pile restent non exécutables. Les zones déclarées plus grandes en mémoire que dans le fichier sont déjà à zéro. Si le chargement échoue, le noyau libère l’espace partiellement construit. [Validation ELF](kernel/src/elf.rs) · [Construction des pages](kernel/src/loader.rs)
3. **Lui donner le processeur.** Le noyau prépare un contexte initial avec l’adresse de la première instruction et le sommet de la pile. Il inscrit la tâche parmi celles qui peuvent tourner. Lorsqu’elle est choisie, le chemin de retour installe ses tables mémoire et l’instruction ARM `eret` restaure le contexte. Le processeur commence alors `init` en EL0. Ce même chargeur servira ensuite à lancer d’autres programmes. [Création du processus](kernel/src/process.rs) · [Mise en file](kernel/src/sched.rs)

**Qu’est-ce qui rend la mémoire privée ?** L’allocateur physique suit les blocs de RAM de 4 Kio disponibles. Chaque processus possède ses propres tables qui associent une adresse virtuelle à un bloc physique et à ses permissions. Deux processus peuvent donc employer la même adresse virtuelle pour deux pages différentes. À l’entrée d’un appel depuis EL0, le noyau remplace la table utilisateur active par une table vide. Pour lire ou écrire un tampon du demandeur, il parcourt explicitement les tables de ce processus. Avant de revenir en EL0, il réinstalle celles de la tâche choisie. [Allocateur physique](kernel/src/pmm.rs) · [Espaces d’adressage](kernel/src/aspace.rs) · [Retour vers EL0](kernel/src/process.rs)

**Jusqu’où va ce chemin sur les autres cibles ?** Sur PC, le banc vérifie la pagination PAE en 32 bits, les quatre niveaux en 64 bits, les protections et les entrées PCI. Il relit aussi les tables actives depuis QEMU. L’ordonnanceur et la chaîne `init → echod` décrits ici correspondent à ARM64. Le Pi 4 B émulé possède sa propre entrée et ses pilotes de carte. [Protections PC](docs/superpowers/specs/2026-12-01-pc-demarrage-protections.md) · [Essais PCI](tests/test_x86_net.py) · [Port Pi](kernel/src/platform/raspi4)

## 4. Une lecture de fichier, instruction par instruction

Prenons une commande réelle du shell de laboratoire, `cat /etc/app-versions.tsv`. Elle affiche le catalogue des applications livré avec le noyau. Voici le parcours d’un bloc de texte.

1. **Ouvrir.** `cat` demande un flux en lecture. Comme le chemin commence par `/`, sa bibliothèque part de la capacité de racine du processus. Le noyau vérifie les droits sur ce répertoire, parcourt `etc` puis `app-versions.tsv` et crée un objet « fichier ouvert » dont le curseur est au début. Le programme reçoit un identifiant valable dans sa propre table. [Commande cat](user/src/bin/cat.rs) · [Résolution du chemin](user/src/lib.rs) · [Ouverture dans le VFS](kernel/src/vfs.rs)
2. **Demander 256 octets.** La bibliothèque place le numéro de `read` (**14**) dans le registre `x8`, l’identifiant dans `x0`, l’adresse du tampon dans `x1` et sa taille dans `x2`. Puis elle exécute `svc #0`. Le processeur entre en EL1. Le code d’exception sauvegarde les registres et le noyau sélectionne `sys_read`. [ABI ARM64](docs/abi/syscalls-v1.md) · [Traitement de read](kernel/src/process.rs)
3. **Contrôler avant de lire.** L’identifiant réunit un numéro de case et une génération. Une fois la case fermée, un ancien identifiant ne donne aucun droit sur son prochain occupant. Le noyau exige le droit `READ`, reconnaît l’objet fichier et vérifie que toute la plage de destination est accessible en écriture dans l’espace du demandeur. Une adresse invalide renvoie `-EFAULT` et le curseur reste à sa place. [Table des capacités](kernel/src/caps.rs) · [Validation de la mémoire utilisateur](kernel/src/uaccess.rs)

![Le noyau vérifie la case, sa génération, le type d’objet et les droits avant d’accéder aux données.](docs/rapport/isolation.svg)

4. **Rendre les octets.** Le VFS lit l’arbre déjà en RAM au curseur courant, avance ce curseur du nombre d’octets lus, puis le noyau copie ces octets du tampon noyau au tampon utilisateur. Au retour en EL0, `x0` contient le nombre obtenu. `cat` écrit ces octets sur sa sortie et recommence. Un retour de zéro marque la fin du fichier. Deux ouvertures ont deux curseurs indépendants. Dupliquer la capacité d’un fichier déjà ouvert partage son curseur. [Lecture du fichier](kernel/src/vfs.rs) · [Test des curseurs](user/src/bin/file_stream.rs)

Le disque intervient au chargement du volume et à sa synchronisation. Cette lecture du catalogue peut donc se terminer entièrement en mémoire.

## 5. Qui tourne pendant qu’un programme attend ?

Le même appel `read` peut viser un **tube**, une file d’octets qui relie deux processus. Dans `echo ivoire | cat`, le second programme peut être choisi avant que le premier ait écrit. Si le tube est vide et qu’un écrivain existe, le noyau inscrit le lecteur dans la file d’attente du tube. Il conserve ses registres et recule son adresse de reprise de quatre octets, la taille de l’instruction `svc`. L’ordonnanceur place le contexte d’une tâche prête dans la trame que le processeur va restaurer. [Attente dans le noyau](kernel/src/process.rs) · [Échange des contextes](kernel/src/sched.rs)

![Chronologie de deux processus. Une écriture réveille le lecteur qui peut reprendre son appel et recevoir les octets.](docs/rapport/reprise-lecture.svg)

L’écriture rend le lecteur à nouveau prêt. Quand son tour revient, il réexécute `svc` avec ses arguments conservés. Cette fois il reçoit les octets. Si le dernier écrivain a fermé le tube et que celui-ci est vide, il reçoit zéro. L’horloge à 100 Hz permet aussi de préempter une tâche au profit d’une autre prête. Sans travail, la tâche de repos attend une interruption. [Tube et réveil](kernel/src/pipes.rs) · [Test du tube en EL0](user/src/bin/pipe_basic.rs)

**Et pour le réseau ?** La notification de la carte virtio réveille `netd`. Le gestionnaire d’interruption acquitte la notification. La tâche réseau traite ensuite les trames avec smoltcp, par passages bornés, puis les lecteurs de sockets peuvent reprendre. Sur une connexion d’écho, le service utilisateur lit les octets et demande leur envoi sur le même socket. [Pilote virtio](kernel/src/net.rs) · [Tâche réseau](kernel/src/sockets.rs)

![Trajet d’un écho TCP depuis la carte virtuelle jusqu’au service utilisateur, puis retour par la file de transmission.](docs/rapport/reseau.svg)

Sur Mac M2, QEMU TCG, un processeur virtuel et des messages TCP de 32 octets, le **p95** indique la durée sous laquelle se situent environ 95 % des observations. [Mesures avant et après le réveil par interruption](results/bench/2026-12-01-premier-paquet.json)

| Situation mesurée | Avant, p95 | Après, p95 | Échantillons par version |
|---|---:|---:|---:|
| Connexion ouverte, première réponse après 25 ms de repos | 19,09 ms | 4,20 ms | 320 |
| Nouvelle connexion jusqu’à la première réponse | 31,73 ms | 9,36 ms | 180 |
| Échanges continus sur connexion ouverte | 0,54 ms | 0,62 ms | 240 |

**Découverte.** Le réveil sur interruption profite surtout à la première réponse après une pause. Le p95 en trafic continu augmente légèrement sur ce banc. Le profil SSH facultatif utilise des clés Ed25519 individuelles pour consulter le statut. Le shell général nécessite une construction de laboratoire distincte. [Interopérabilité SSH](tests/test_ssh_admin.py) · [Comparaison avec NAPI sous Linux](https://docs.kernel.org/networking/napi.html)

## 6. Que retrouve-t-on sur le disque après une coupure ?

Lorsqu’une application appelle `sync`, une écriture acceptée en mémoire peut encore attendre dans un cache du périphérique. ivOS sérialise son arborescence vers le second disque virtio et alterne entre deux générations. Il écrit la nouvelle image, demande une synchronisation au périphérique, publie le superbloc de la génération, puis redemande une synchronisation. Au redémarrage, il relit les métadonnées et le contenu avant de retenir la génération valide la plus récente. [Protocole de persistance](kernel/src/fspersist.rs) · [Format de l’image](kernel/src/fsimage.rs)

![Alternance entre deux générations du volume, barrières de synchronisation et décision de reprise après une coupure.](docs/rapport/stockage.svg)

**Découverte.** Tuer QEMU sur l’hôte et simuler la perte d’un cache d’écriture volatil sont deux expériences différentes. Nous utilisons des arrêts forcés de l’invité à des points précis et un modèle de disque qui peut perdre ses écritures non synchronisées. Cinq points de coupure ont laissé une génération entièrement relisible dans les essais d’intégration. Un support ambigu appelle la récupération ou la lecture seule. L’image native complète est encore réécrite à chaque synchronisation, un coût à mesurer sur de grands volumes. [Essais de coupure](tests/test_persist_cut.py) · [Essais du disque](tests/test_blk_persist.py)

**Comment les autres systèmes reprennent.** Sur macOS, APFS utilise la copie sur écriture des métadonnées et propose des instantanés. Sous Windows, NTFS peut rejouer son journal de transactions pour rétablir la cohérence. Sous Linux, ext4 journalise par défaut les métadonnées. Ivoire conserve actuellement deux images complètes de son petit volume. Cette simplicité permet de vérifier la reprise étape par étape, au prix de davantage de données réécrites. [APFS, documentation Apple](https://support.apple.com/en-asia/guide/security/seca6147599e/web) · [NTFS, documentation Microsoft](https://learn.microsoft.com/en-us/windows-server/storage/file-server/ntfs-overview) · [Journal ext4](https://docs.kernel.org/filesystems/ext4/journal.html)

| Volume externe de laboratoire | Lecture et écriture démontrées sur images |
|---|---|
| FAT32 | Lecture à la racine en noms courts 8.3. Création et relecture de petits fichiers pouvant occuper plusieurs grappes contiguës. |
| exFAT | Lecture de noms ASCII dans le périmètre testé. Export binaire borné, synchronisation et relecture après redémarrage. |
| NTFS | Lecture de fichiers résidents à la racine dans la portion de MFT reconnue. Remplacement borné de données résidentes de même taille sur un volume propre compatible. |

Le profil de lecture et celui d’export accordent des droits différents. L’éjection révoque l’accès au volume pour les sessions concernées et une lecture interrompue signale l’échec. Un essai sur une image ne garantit pas la conservation de chaque octet sur une clé USB physiquement arrachée. Le montage automatique de supports réels et les points de restauration utilisateur restent à développer. [Lecture de volumes](tests/test_lab_volume.py) · [Export et reprise](tests/test_export_interruption.py) · [Écriture NTFS](tests/test_ntfs_export.py)

## 7. Du clavier au bureau, puis aux applications

Le premier démarrage du bureau propose la création d’un compte local. Le stockage conserve un sel et un vérificateur PBKDF2-HMAC-SHA256 à 600 000 itérations. Après redémarrage, un mot de passe correct ouvre la session. Le banc vérifie indépendamment le résultat du calcul et le comportement du système en l’absence d’entropie ou de stockage utilisable. Le chiffrement intégral du volume constituerait une protection distincte. [Authentification](tests/test_desktop_auth.py)

![Du rapport virtio au Dock, à l’index des noms et à Reprise. Les changements de l’interface sont dessinés dans le framebuffer.](docs/rapport/bureau.svg)

**Quand on clique sur Navi**, le pilote virtio reçoit le déplacement et le bouton. La tâche d’entrée assemble le rapport puis la session associe les coordonnées à l’icône du Dock. Elle demande au VFS les entrées du dossier personnel `/home` et passe leurs noms au rendu. Comme Navi est intégré au noyau, ce clic suit un appel Rust interne au VFS. Le chemin EL0 → `svc` décrit pour `cat` concerne les programmes utilisateur. [Entrées](kernel/src/input.rs) · [Session et actions du Dock](kernel/src/desktop_session.rs)

Navi offre un aperçu texte et restaure les éléments de Reprise à leur emplacement d’origine. Recherche garde un index des noms et le reconstruit quand l’arborescence change. Ainsi `telechargements` peut retrouver `Téléchargements`. Le bureau propose le français, l’anglais et les dispositions FR AZERTY, US QWERTY et US International. Les dossiers par compte et la présentation des volumes montés font partie de la conception validée. [Index et Reprise](kernel/src/desktop_files.rs) · [Organisation du bureau](docs/superpowers/specs/2026-12-03-bureau-et-arborescence.md)

**Compatibilité applicative.** Sur ARM64, un programme natif `.ivo` utilise aujourd’hui le format ELF statique et l’ABI Ivoire. Le catalogue indique version, architecture, ABI et empreinte. Le shell sélectionne une version installée avec `run nom@1.2.3`. Deux expériences x86-64 séparées ont exécuté en mode utilisateur un PE32+ autonome et un Mach-O statique. Le premier a renvoyé 144, le second 73. Chaque profil lance un seul programme par démarrage. Le DMG témoin a été extrait sur l’hôte. Les applications Windows ou macOS ordinaires et le runtime Node.js restent des objectifs. [Versions applicatives](docs/abi/applications-versionnees.md) · [Essai PE](tests/test_x86_pe_user.py) · [Essai Mach-O](tests/test_x86_macho_user.py)

Le shell crée des archives avec `zip /tmp/documents.zip note.txt bilan.txt` et les extrait avec `unzip /tmp/documents.zip -d /tmp/documents`. Les fichiers indiqués sont archivés sous leur nom de base, avec DEFLATE lorsque la compression réduit leur taille. Les fichiers existants sont préservés. Le SDK Rust expose les codecs dans `libivoire::archive`. La commande accepte un ZIP de 64 Kio et des fichiers sources ou décompressés de 128 Kio chacun. [Test des commandes ZIP en invité ARM64](tests/test_zip_commands.py)

Le shell sait aussi lister des ZIP et restituer leurs membres stockés ou Deflate, lire des fichiers réguliers dans un TAR.GZ, et lister des RAR4/5 avec extraction de membres stockés. Les limites actuelles du lecteur sont 64 Kio d’entrée et 128 Kio après décompression. Les membres RAR compressés ou chiffrés sont hors du périmètre validé. [Tests de lecture](tests/test_lecture.py) · [Tests TAR.GZ](tests/test_targz.py)

## 8. Ce que les mesures ont changé, et comment les reproduire

**La limite de mesure change la conclusion.** Sur le bureau HiDPI, le banc a injecté 90 frappes sur trois démarrages. Le p95 atteint **6,049 ms** jusqu’à la lecture du pixel attendu en mémoire vidéo, et **75,924 ms** jusqu’à la capture complète et à sa vérification sur l’hôte. Sur le Pi émulé, le banc a observé **59,91 images/s** avec quatre échéances dépassées sur 360 captures demandées à 60 Hz. Mesurer le délai physique entre la touche et la lumière de l’écran demandera un appareil réel. [Données du banc ARM64](results/bench/2026-12-03-arm64.json) · [Banc graphique](tools/bench_desktop.py)

**Le caractère de la charge compte.** L’étude de cache initiale a simulé sur l’hôte des lectures séquentielles, uniformes, par phases ou concentrées sur un ensemble souvent réutilisé. Sur la trace séquentielle testée, LRU, CLOCK, ARC et l’oracle théorique ratent toutes les lectures. Sur certaines traces par phases, l’oracle conserve une marge. Cela donne un critère pour une future optimisation. Il faudra annoncer la charge, comparer aux politiques simples, puis vérifier le gain dans le noyau. [Étude et reproduction](research/cache_study/README.md)

**Essayer depuis un clone.** Sur un hôte macOS ou Linux, prévoir Python 3.11 ou ultérieur, rustup, QEMU 11.1.2 avec réseau utilisateur et affichage Cocoa ou GTK. Le banc PC utilise aussi Clang et les émulateurs QEMU i386 et x86-64. Le test Mach-O qui fabrique son exécutable utilise l’éditeur de liens Apple sur macOS. Les dépendances Rust embarquées sont compilées avec les versions verrouillées.

```sh
git clone https://github.com/kevkotuto/ivoire-os.git
cd ivoire-os
rustup toolchain install 1.95.0 --profile minimal --target aarch64-unknown-none-softfloat
python3 -m tools.desktop
# Démarrer la même session avec le pilote VirtIO GPU 2D
python3 -m tools.desktop --graphics virtio-gpu
```

Depuis la racine du clone, `python3 -m tools.x86` lance le banc PC. Pour vérifier le parcours du bureau et la conservation des données sur un disque de test dédié, lancer ces deux commandes.

```sh
python3 -m unittest tests.test_desktop_session tests.test_desktop_auth -v
python3 -m unittest tests.test_server_net_irq tests.test_persist_cut -v
```

**Autres limites du noyau.** Les cœurs secondaires ARM64 démarrent et reçoivent des interruptions inter-cœurs. L’ordonnancement général d’applications sur plusieurs cœurs reste en chantier. Dans les VM gérées, le lanceur désactive la fusion des pages et propose des écritures privées. L’isolation des canaux auxiliaires matériels reste à évaluer. [Essais multicœurs](tests/test_smp.py) · [Isolation des VM](tests/test_vm_isolation.py)

**Prochaines preuves attendues.** Le projet vise les postes de travail de l’administration ivoirienne. La qualification pour le déploiement comprend notamment un audit de sécurité indépendant. Sur PC, isoler deux programmes dans un même démarrage et émettre une première trame Ethernet. Sur Pi 4 B, valider écran, clavier, souris et stockage sur la carte physique. Pour le bureau et le serveur, éprouver les mises à jour et la récupération, élargir le stockage et mesurer la latence sous charge sur du matériel représentatif. Aucun classement de performances face à macOS, Windows ou Linux ne découle des essais actuels. [Banc PC](tools/x86.py) · [Profil Raspberry Pi](tools/raspi4.py) · [Tests disponibles](tests)
