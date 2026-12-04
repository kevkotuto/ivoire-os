# Premier noyau ARM64 — état de développement

Sources originales Rust `no_std` et assembleur AArch64 pour le preset QEMU virt. Le banc du démarrage et des protections mémoire vérifie 30 lancements sous QEMU 11.1.2.

Depuis la racine du dépôt, lancer les contrôles suivants sur macOS ARM64.

```sh
python3 -m unittest discover -s tests -v
python3 -O -m unittest discover -s tests -v
python3 -m tools.arm64_local
```

La dernière commande exige Rust 1.95.0 accessible par l’alias local `stable`,
le Mac ARM64 et Clang. Elle vérifie Rust sur la **cible hôte**, assemble les fichiers
AArch64, puis lie des **fixtures synthétiques** au script de liens réel.
Ces fixtures remplacent les fonctions Rust par des stubs, ne doivent jamais
être démarrées ou distribuées comme noyau, et ne valident pas le runtime Rust.
Leur manifeste indique explicitement `guest_boot_tested: false`.

Pour préparer le test complet dans un environnement autorisant les téléchargements
et l’installation des outils, installer la toolchain fixée par `rust-toolchain.toml`
avec la cible `aarch64-unknown-none-softfloat`, et QEMU **11.1.2**. La formule
Homebrew courante peut évoluer ; le test refusera une autre version. `rustfmt`
est un composant facultatif à ajouter pour le formatage.

```sh
rustup toolchain install 1.95.0 --profile minimal --target aarch64-unknown-none-softfloat
python3 -m tools.arm64 --qemu /chemin/vers/qemu-system-aarch64
```

La toolchain nommée `1.95.0` est préférée ; l’alias `stable` est accepté seulement
s’il annonce exactement cette version. Les builds Cargo sont sans réseau,
avec lockfile, flags de liens explicites et cinq variantes exclusives.
Les profils debug/release passent chacun les cinq scénarios, le normal étant
répété trois fois, soit 14 lancements au total. Les ELFs sont inspectés avant QEMU.
`build/arm64/kernel.elf` contient uniquement une copie d’une image normale inspectée.

Les journaux et le manifeste sont dans `results/arm64-reference/`. Un outil absent,
une erreur de lien ou une observation incorrecte provoque une sortie non nulle ;
aucun test n’est présenté comme réussi par simple absence de QEMU.

## Lot 2 — MMU et protections

```sh
python3 -m tools.arm64 --qemu "$(which qemu-system-aarch64)"   # 30 lancements QEMU
python3 -m tools.arm64_mutations                                # 10 mutants, arbre propre exigé
```

`kernel/src/arch/aarch64/pagetable.rs` est un module pur (builder + walker indépendant) testable sur
l'hôte : `rustc --edition 2024 --test kernel/src/arch/aarch64/pagetable.rs`. `mmu.rs` active la MMU.

## Serveur et shell de laboratoire sous QEMU ARM64

Le profil `server` démarre le service d’écho. Le shell TCP sur le port 2222
est réservé au profil `lab-shell-insecure`. Le profil ordinaire n’embarque
ni `sh` ni `shd`. En laboratoire, rediriger le port du shell exclusivement
vers `127.0.0.1`. Ce shell de test envoie son mot de passe partagé en clair.

```sh
python3 -m unittest tests.test_server_security tests.test_server_shell -v
```

### Source d’aléa pour une VM

L’émulateur peut fournir l’aléa du système hôte à l’invité via virtio-rng. Activer
cette source sur un hôte de confiance avec `tools.arm64.qemu_rng_options()`, ou
ajouter explicitement les options suivantes à QEMU.

```sh
-object rng-random,id=entropy,filename=/dev/urandom
-device virtio-rng-device,rng=entropy,max-bytes=16384,period=1000
```

Le débit maximal est de 16 Kio/s par VM. L’appel EL0 `getrandom` renvoie
`-ENODEV` quand aucun périphérique compatible n’est attaché.

```sh
python3 -m unittest tests.test_rng -v
```

## Volume de laboratoire sous QEMU ARM64

Le profil Cargo `lab-volume`, associé à `lab-shell-insecure`, active `lire --volume @volume [fichier]` dans la
session de laboratoire. Ajouter un fichier image brute temporaire comme troisième
disque virtio, après les disques de test et de persistance. Attacher l’image avec
`-drive file=volume.img,if=none,id=hd2,format=raw,readonly=on` et
`-device virtio-blk-device,drive=hd2`. Limiter les redirections TCP du serveur à
`127.0.0.1` pour ce profil de laboratoire.

Le noyau exige la négociation du mode lecture seule sur ce disque. La capacité
de lecture arrive dans le lecteur incorporé `lire` quand la session appelle la
commande ci-dessus. Le profil serveur standard conserve le chemin des fichiers
ordinaires, par exemple `lire --volume /tmp/image.img`.

La commande `ejecter @volume` révoque l’accès au disque de lecture seule pour toutes les sessions. Le lecteur applicatif reçoit seulement le droit de lecture. Le shell de laboratoire détient en plus le droit d’éjection. Le prochain démarrage réénumère les disques. Ce mécanisme utilise le périphérique virtio émulé.

Le banc utilise les trois images compressées fournies. Il attache des copies
temporaires et compare leurs empreintes avant et après la lecture. Les images
FAT32 et exFAT proviennent du formateur de macOS. L’image NTFS a été créée avec
`mkntfs` 2022.10.3, puis `ntfscp` y a ajouté `IVOIRE.TXT`.

```sh
python3 -B -m unittest tests.test_lab_volume
```


### Export sur une image inscriptible

Le banc ARM64 peut activer `lab-volume-write` et fournir explicitement une image brute inscriptible comme troisième disque virtio. Le serveur ordinaire et le profil `lab-volume` conservent leurs permissions initiales. Le processus `exporter` copie une source locale, relit le fichier produit et attend la synchronisation avant de confirmer le succès.

```sh
exporter /tmp/note @volume NOTE.TXT
exporter --remplacer /tmp/note @volume IVOIRE.TXT
ejecter @volume
```

La première commande crée un nouveau fichier FAT32 ou exFAT à la racine, avec un nom ASCII 8.3 et un contenu non vide jusqu’à 64 Kio pouvant occuper plusieurs grappes libres consécutives. La seconde cible un volume NTFS de laboratoire propre avec journal vierge et un fichier résident préexistant de même longueur. Les tests ci-dessous couvrent aussi les interruptions d’export et de persistance.

```sh
python3 -m unittest tests.test_volume_export tests.test_export_interruption tests.test_volume_io tests.test_persist_cut -v
```
