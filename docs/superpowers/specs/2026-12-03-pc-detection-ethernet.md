# Détection de la carte Ethernet sur les PC 32 et 64 bits

Les deux images ordinaires du noyau reconnaissent le contrôleur Ethernet virtio PCI moderne présenté par QEMU. L’absence de la carte laisse le démarrage se terminer normalement.

Les deux architectures partagent un point d’entrée Multiboot en mode protégé 32 bits. Une fonction commune y lit l’espace de configuration PCI du segment zéro. Elle part du bus zéro et suit les ponts configurés par le firmware. Elle vérifie l’identifiant fournisseur et périphérique `1af4:1041` et la classe Ethernet `0200`. Le scan se termine dès la première correspondance et visite chaque bus au plus une fois. L’accès aux ports de configuration précède le démarrage de tout autre processeur. Une utilisation ultérieure en mode multicœur devra synchroniser la sélection d’adresse et la lecture.

Le diagnostic s’affiche après les vérifications de protection mémoire. Cette étape identifie le matériel. L’initialisation des files virtio, l’activation du transfert direct en mémoire, les interruptions réseau et l’échange de trames appartiennent au jalon suivant. Les essais portent sur Ethernet virtuel, sous QEMU i440FX.

Depuis la racine du dépôt :

```sh
python3 -m tools.x86
python3 -m unittest -v tests.test_x86_net
```

Le banc principal démarre le même noyau avec et sans carte pour chaque architecture et conserve les transcriptions dans `build/x86/verification.json`. Pour placer les résultats du contrôle dans un répertoire temporaire, exécuter d’abord `export IVOIRE_PC_BUILD_DIR="$(mktemp -d)"` dans le terminal. Les images et le rapport sont alors conservés dans ce dossier temporaire. Le test dédié ajoute des configurations PCI pour contrôler que le noyau distingue les modèles de cartes et trouve un périphérique derrière un pont. [Spécification Virtio PCI](https://docs.oasis-open.org/virtio/virtio/v1.3/virtio-v1.3.html).
