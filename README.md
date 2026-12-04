# Ivoire OS

**Rapport technique · 4 décembre 2026**

Un noyau indépendant en Rust, un serveur expérimental et un premier bureau ARM64 pour explorer les besoins des postes de travail en Côte d’Ivoire.

[Lire ou imprimer le rapport en huit pages (PDF)](docs/rapport/ivoire-os.pdf)

## 1. Ce qui démarre aujourd’hui

Sur la machine virtuelle ARM64, on peut créer un compte, redémarrer, se connecter et arriver sur un bureau dessiné par Ivoire OS. Le Dock ouvre **Classeur**, **Recherche**, **Réglages** et **Bac**. Un fichier envoyé au Bac reste restaurable après un redémarrage. La capture ci-dessous provient du framebuffer de l’invité pendant le test du bureau. [Parcours vérifié dans QEMU](tests/test_desktop_session.py)

![Bureau ARM64 d’Ivoire OS, avec le Dock et ses quatre icônes en bas de l’écran.](docs/rapport/bureau.png)

| Cible | Résultat atteint | Validation qui reste à faire |
|---|---|---|
| ARM64, machine virtuelle | Serveur TCP, processus isolés, stockage persistant et bureau avec connexion locale | Charge prolongée représentative et durcissement pour l’exploitation |
| PC x86 et x86-64 | Démarrage, protections mémoire et détection Ethernet PCI sur les deux architectures | Pilote réseau actif et services du noyau commun |
| Raspberry Pi 4 B | Démarrage, framebuffer et premières entrées USB sur la carte émulée | Démarrage sur carte physique, ports USB-A et stockage |

Le projet vise à terme un usage administratif. Les résultats de ce rapport proviennent de prototypes, de modèles et de machines virtuelles. Les essais sur un parc réel, l’audit de sécurité indépendant et la qualification de déploiement restent ouverts. Les pages suivantes décrivent les mécanismes, leurs preuves et les limites observées.

## 2. Quatre noyaux, quatre points de départ

Le noyau décide quel programme peut utiliser une page mémoire, recevoir du temps processeur ou accéder à un périphérique. Une interface graphique familière peut donc cacher des architectures très différentes. Pour situer Ivoire OS, la comparaison la plus instructive porte sur **le trajet d’une demande** et sur la quantité de logiciel qui s’appuie déjà sur ce trajet.

| Noyau | Comment il organise ce travail | Conséquence pour Ivoire OS |
|---|---|---|
| **XNU**, utilisé par macOS | Apple associe Mach, des composants BSD et I/O Kit. On retrouve dans son arbre source des sous-systèmes distincts pour les primitives Mach, les services BSD et l’interface des pilotes. | Savoir lire un Mach-O constitue une première étape. Une application Mac ordinaire attend également des bibliothèques, un chargeur dynamique et des frameworks. |
| **Windows NT** | L’exécutif fournit notamment les gestionnaires d’objets, de mémoire, de processus et d’entrées-sorties. Un processus utilisateur dispose d’un espace virtuel et d’une table de handles privés. | Le format PE décrit comment disposer un programme en mémoire. Une application Win32 attend aussi les API qui donnent un sens à ses appels. |
| **Linux** | Le VFS présente aux programmes une interface commune à plusieurs systèmes de fichiers. Les pilotes et services du noyau peuvent être intégrés à la compilation ou fournis par des modules selon la configuration. | Ivoire possède son propre VFS. Pour l’instant, les lecteurs FAT, exFAT et NTFS inspectent des volumes selon un périmètre borné. |
| **Ivoire OS** | Le cœur ARM64 est écrit en Rust avec des entrées en assembleur. Une ABI propre relie les programmes ELF aux services du noyau. Des capacités portent les droits sur les objets. | Une petite équipe peut suivre un appel du programme jusqu’au périphérique. Chaque nouvelle API ou famille de matériel demande encore une implémentation et des essais. |

![Architecture ARM64. Les processus utilisateur passent par les appels système et les capacités avant d’atteindre les services et pilotes du noyau.](docs/rapport/architecture.svg)

La pile IP embarque **smoltcp** et le profil SSH emploie une adaptation de **Sunset**. Le bureau expérimental est actuellement dessiné dans le noyau. Cette proximité facilite les premiers tests graphiques et agrandit aussi le périmètre de code privilégié. [XNU, sources Apple](https://github.com/apple-oss-distributions/xnu) · [Exécutif Windows](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/windows-kernel-mode-executive-support-library) · [Modes et handles Windows](https://learn.microsoft.com/en-us/windows-hardware/drivers/gettingstarted/user-mode-and-kernel-mode) · [VFS Linux](https://docs.kernel.org/filesystems/vfs.html) · [Modules Linux](https://docs.kernel.org/kbuild/modules.html) · [ABI Ivoire](docs/abi/syscalls-v1.md)

## 3. Du premier octet au premier processus

Le processeur exécute des instructions binaires. Le compilateur Rust et l’assembleur tournent sur la machine de développement. L’éditeur de liens place ensuite le code, les données et les points d’entrée aux adresses prévues. Au démarrage, quelques routines en assembleur établissent les conditions dont Rust a besoin, notamment une pile utilisable et une mémoire correctement initialisée. [Sources de démarrage](kernel/src/arch) · [Construction des programmes](tools/build_user.py)

![Trois chemins de démarrage. La machine ARM64 virtuelle atteint init, le modèle Raspberry Pi atteint son profil carte, et les PC passent leurs vérifications dans les deux modes.](docs/rapport/boot.svg)

**Sur ARM64 virt**, le noyau configure la mémoire virtuelle, les exceptions, le contrôleur d’interruptions et l’horloge. Le profil serveur retrouve son volume, prépare les capacités de départ et lance le premier processus, `/bin/init`. Ce processus peut démarrer un service comme l’écho TCP. Pour le Pi 4 B, le code partage plusieurs composants avec ce noyau, mais le framebuffer et l’USB suivent les périphériques propres à la carte. [Entrée serveur](kernel/src/server.rs) · [Support Pi 4](kernel/src/platform/raspi4)

**Sur PC**, le port 32 bits utilise la pagination PAE. Le port x86-64 entre en mode long et installe des tables à quatre niveaux. Le code exécutable est protégé en écriture, les pages de données et de pile en exécution. Le banc déclenche des fautes attendues, puis lit depuis QEMU le registre CR3 et les tables réellement utilisées. Cette seconde lecture permet de repérer une éventuelle autre adresse qui donnerait accès à la même page physique avec des droits plus larges. [Protections PC](docs/superpowers/specs/2026-12-01-pc-demarrage-protections.md) · [Contrôle des tables actives](tools/x86_paging.py)

**Découverte.** Un message « carte détectée » prouve que le noyau sait identifier le périphérique. Envoyer un paquet exige encore de négocier les fonctions de la carte, préparer ses files et traiter les complétions. Nous avons séparé ces deux critères. Le banc PC teste déjà la présence, l’absence et la découverte derrière un pont PCI. L’échange effectif de trames appartient aujourd’hui au profil ARM64. [Essais Ethernet PC](tests/test_x86_net.py)

## 4. Mémoire, tâches et droits d’accès

Sur ARM64, les programmes s’exécutent au niveau **EL0**. Le noyau utilise **EL1**. Chaque processus utilisateur reçoit un espace d’adressage privé et une table de capacités. Prenons un programme qui doit lire un fichier. Il présente au noyau un identifiant de sa propre table. Le noyau vérifie sa validité, la nature de l’objet et le droit demandé avant de copier les données. Une capacité transmise à un autre processus peut porter des droits plus restreints. [Capacités](kernel/src/caps.rs) · [Copie entre utilisateur et noyau](kernel/src/usercopy.rs)

![Décision d’accès à un objet. Un identifiant périmé, un type incompatible ou un droit absent conduisent à un refus.](docs/rapport/isolation.svg)

Un processus peut se bloquer en attendant un octet sur un tube pendant qu’un autre continue son calcul. Une interruption d’horloge permet au noyau de reprendre la main. Les essais couvrent la préemption, le réveil de tâches, la fin d’un enfant et la restitution des ressources. Les cœurs ARM64 secondaires démarrent et échangent des interruptions. L’ordonnancement général de plusieurs applications sur plusieurs cœurs reste un chantier distinct. La commande `taches` expose déjà un état des processus dans le shell du laboratoire. [Ordonnanceur](kernel/src/sched_core.rs) · [Essais multicœurs](tests/test_smp.py)

**Découverte.** Un quota calculé sur les seuls octets déclarés dans un exécutable peut sous-estimer son coût réel. La protection mémoire travaille par pages. Le chargeur doit donc comptabiliser toutes les pages effectivement mappées et restituer ces ressources à la fin du processus. [Chargeur ELF](kernel/src/elf.rs) · [Chargement d’un processus](kernel/src/loader.rs)

À l’échelle de plusieurs VM, le lanceur désactive la fusion des pages et propose des écritures privées et un mode exclusif pour les instances qu’il gère. Ces mesures réduisent des formes précises de partage. La résistance à tous les canaux auxiliaires d’un processeur ou d’un stockage physique demanderait des preuves supplémentaires. Windows documente aussi la séparation des espaces virtuels et Linux les mécanismes de partage contrôlé des pages. [Isolation des VM Ivoire](tests/test_vm_isolation.py) · [Mémoire Windows](https://learn.microsoft.com/en-us/windows-hardware/drivers/gettingstarted/user-mode-and-kernel-mode) · [Mémoire Linux](https://docs.kernel.org/admin-guide/mm/concepts.html)

## 5. Le coût du premier paquet réseau

Sur ARM64, la carte virtuelle annonce la réception d’une trame. Une interruption passe par le contrôleur GICv2 et réveille la tâche réseau `netd`. La pile smoltcp traite les protocoles Ethernet, IPv4 et TCP utilisés par le banc. Un service utilisateur lit ensuite les octets de son socket et renvoie sa réponse. Le traitement se fait par lots bornés pour laisser les autres tâches avancer. Linux documente un problème analogue avec NAPI, qui combine notifications et traitement sous budget. [Pilote Ivoire](kernel/src/net.rs) · [Pile réseau](kernel/src/netstack.rs) · [NAPI sous Linux](https://docs.kernel.org/networking/napi.html)

![Trajet d’un écho TCP depuis la carte virtuelle jusqu’au service utilisateur, puis retour par la file de transmission.](docs/rapport/reseau.svg)

Nous avons comparé deux versions sur le même Mac M2 avec QEMU TCG et un processeur virtuel. Le banc envoie 32 octets via le réseau local redirigé de QEMU. Le **95e percentile**, ou p95, est la durée au-dessous de laquelle se trouvent environ 95 % des observations. [Échantillons et protocole](results/bench/2026-12-01-premier-paquet.json)

| Situation mesurée | Avant, p95 | Après, p95 | Échantillons par version |
|---|---:|---:|---:|
| Connexion ouverte, première réponse après 25 ms de repos | 19,09 ms | 4,20 ms | 320 |
| Nouvelle connexion jusqu’à la première réponse | 31,73 ms | 9,36 ms | 180 |
| Échanges continus sur connexion ouverte | 0,54 ms | 0,62 ms | 240 |

**Découverte.** L’utilisateur qui reprend une activité après une pause payait l’attente du réveil réseau. Le passage aux interruptions réduit surtout cette attente. La légère hausse du p95 en trafic continu explique pourquoi nous suivons les deux situations. Ces mesures décrivent une boucle virtuelle locale. La radio Wi-Fi, un réseau d’administration et des machines physiques exigent chacun leur propre protocole de mesure.

**Administration.** Le profil SSH facultatif authentifie des clés Ed25519 individuelles et autorise la consultation du statut. Le banc utilise un vrai client OpenSSH et vérifie les refus d’identité, de commande et de redirection. Le shell général de développement est activé par une option de laboratoire distincte. La maturité d’un serveur de production dépendra aussi de mises à jour sûres, d’audits et d’essais d’exploitation prolongés. [Tests SSH](tests/test_ssh_admin.py) · [Charge et restitution des ressources](tests/test_server_soak.py)

## 6. Que retrouve-t-on sur le disque après une coupure ?

Lorsqu’une application appelle `sync`, une écriture acceptée en mémoire peut encore attendre dans un cache du périphérique. Ivoire OS sérialise son arborescence vers le second disque virtio et alterne entre deux générations. Il écrit la nouvelle image, demande une synchronisation au périphérique, publie le superbloc de la génération, puis redemande une synchronisation. Au redémarrage, il relit les métadonnées et le contenu avant de retenir la génération valide la plus récente. [Protocole de persistance](kernel/src/fspersist.rs) · [Format de l’image](kernel/src/fsimage.rs)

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

![Du rapport virtio au Dock, à l’index des noms et au Bac. Les changements de l’interface sont dessinés dans le framebuffer.](docs/rapport/bureau.svg)

**Classeur et Recherche.** Le compte actuel dispose de `/home`. Classeur y ouvre les vrais dossiers, offre un aperçu texte et restaure les éléments du Bac à leur emplacement d’origine. Recherche garde un index des noms et le reconstruit quand l’arborescence change. Ainsi `telechargements` peut retrouver `Téléchargements`. Le bureau propose le français, l’anglais et les dispositions FR AZERTY, US QWERTY et US International. Les dossiers par compte et la présentation des volumes montés font partie de la conception validée. [Index et Bac](kernel/src/desktop_files.rs) · [Organisation du bureau](docs/superpowers/specs/2026-12-03-bureau-et-arborescence.md)

**Compatibilité applicative.** Sur ARM64, un programme natif `.ivo` utilise aujourd’hui le format ELF statique et l’ABI Ivoire. Le catalogue indique version, architecture, ABI et empreinte. Le shell sélectionne une version installée avec `run nom@1.2.3`. Deux expériences x86-64 séparées ont exécuté en mode utilisateur un PE32+ autonome et un Mach-O statique. Le premier a renvoyé 144, le second 73. Chaque profil lance un seul programme par démarrage. Le DMG témoin a été extrait sur l’hôte. Les applications Windows ou macOS ordinaires et le runtime Node.js restent des objectifs. [Versions applicatives](docs/abi/applications-versionnees.md) · [Essai PE](tests/test_x86_pe_user.py) · [Essai Mach-O](tests/test_x86_macho_user.py)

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
```

Depuis la racine du clone, `python3 -m tools.x86` lance le banc PC. Pour vérifier le parcours du bureau et la conservation des données sur un disque de test dédié, lancer ces deux commandes.

```sh
python3 -m unittest tests.test_desktop_session tests.test_desktop_auth -v
python3 -m unittest tests.test_server_net_irq tests.test_persist_cut -v
```

**Prochaines preuves attendues.** Sur PC, isoler deux programmes dans un même démarrage et émettre une première trame Ethernet. Sur Pi 4 B, valider écran, clavier, souris et stockage sur la carte physique. Pour le bureau et le serveur, éprouver les mises à jour et la récupération, élargir le stockage et mesurer la latence sous charge sur du matériel représentatif. Aucun classement de performances face à macOS, Windows ou Linux ne découle des essais actuels. [Banc PC](tools/x86.py) · [Profil Raspberry Pi](tools/raspi4.py) · [Tests disponibles](tests)
