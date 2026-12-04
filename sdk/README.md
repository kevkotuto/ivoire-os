# SDK natif ivOS

Les applications natives ivOS portent l’extension **.ivo**. Sans option `-o`, le SDK produit le fichier à côté du premier source, par exemple `bonjour.ivo` pour `bonjour.c`.

Le kit C compile des applications et des bibliothèques pour ivOS ARM64. Il utilise Clang et le linker du toolchain Rust 1.95.0 du projet. Depuis la racine du dépôt, compiler les trois exemples avec les commandes suivantes.

```sh
python3 -m tools.sdk app sdk/c/examples/bonjour.c -o build/sdk/bonjour.ivo
python3 -m tools.sdk lib sdk/c/examples/couleurs.c -o build/sdk/couleurs.ivlib
python3 -m tools.sdk app sdk/c/examples/palette.c -o build/sdk/palette.ivo
python3 -m unittest tests.test_sdk_c
```

## Applications et bibliothèques

Une application fournit le point d’entrée C `_start`. Le shell transmet sa console dans le premier emplacement de capacité. Une application Rust peut réutiliser `libivoire` dans le dossier `user/`, notamment son module public `archive`.

Le test installe les fichiers sur un disque temporaire et exécute les commandes suivantes dans le shell de l’invité QEMU.

```sh
run /bonjour.ivo
run /palette.ivo --lib /couleurs.ivlib
```

Le second exemple reçoit la capacité de lecture et d’exécution de la bibliothèque dans l’emplacement 1. Il demande l’adresse de `ivlib_abi_version` puis de `ivlib_rgb` avec `ivos_ivlib_symbol`. Il appelle la fonction avec trois composantes, vérifie le résultat `0x123456` et affiche `ivlib_rgb OK`. La lecture des métadonnées et le chargement du code interviennent lors de la première résolution réussie. Les résolutions suivantes retrouvent les exports de cette même image en mémoire, même si le fichier a changé entre-temps.

## Profil ivlib v1

Une `.ivlib` est un objet partagé ELF64 AArch64 du profil ivOS. Le module peut exporter jusqu’à 32 fonctions C dont les noms commencent par `ivlib_`. Un nom occupe au maximum 63 octets ASCII. Le module exporte obligatoirement `ivlib_abi_version`. Le client en vérifie le résultat avant d’appeler les autres fonctions.

Le profil v1 convient aux petites fonctions autonomes. Il regroupe le code indépendant de sa position et ses constantes dans une page de 4 Kio. Le fichier complet peut occuper jusqu’à 64 Kio avec ses tables de symboles. Le noyau valide les segments et les exports, puis installe une page en lecture et exécution dans le processus appelant. Chaque processus peut conserver quatre bibliothèques jusqu’à sa terminaison. Le shell accepte une bibliothèque explicite avec `--lib`.

Les données globales modifiables, les dépendances entre modules, les constructeurs et les relocalisations dynamiques demandent un profil ultérieur. Une DLL Windows utilise un autre format et une autre ABI. Les modules ivOS utilisent les registres généraux du profil ARM64. [Contrat des appels système](../docs/abi/syscalls-v1.md)

## Serveur MCP dans ivOS

Le programme ARM64 `/bin/mcp` lit une requête JSON-RPC 2.0 UTF-8 par ligne sur son entrée standard et écrit les réponses sur sa sortie standard. Il termine à la fermeture de l’entrée. Dans le shell du profil de laboratoire, on peut lui fournir un fichier de requêtes avec `/bin/mcp < /requetes.jsonl`. Un client peut aussi lui transmettre des capacités de tubes pour dialoguer pendant son exécution.

Le serveur négocie le profil MCP `2025-06-18`. Le client envoie `initialize`, puis `notifications/initialized`, avant `tools/list` et `tools/call`. Chaque trame accepte 4 096 octets et 24 niveaux d’imbrication. [Transport stdio](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports)

| Outil | Arguments | Résultat |
| --- | --- | --- |
| `os_info` | `{}` | Architecture du binaire et version de l’ABI du noyau |
| `processes` | `{}` | Identifiants et états des tâches du dernier instantané du noyau |
| `mkdir` | `{"name":"Atelier"}` | Crée un enfant direct du répertoire de travail si sa capacité accorde l’écriture |

Le pont MCP lancé sur l’hôte offre des opérations distinctes, notamment le pilotage de la VM. [Configuration du pont hôte](../docs/mcp.md)

## Proxy HTTP des applications Rust

Une application possédant une socket TCP neuve et une capacité de lecture sur le répertoire racine peut appeler `libivoire::http::get_ipv4(socket, root, origin, path)`. Ce client HTTP/1.1 lit le choix des Réglages dans `/etc/http.proxy`, envoie le GET à l’origine ou au proxy IPv4 et laisse l’application lire la réponse sur la socket. Le flux utilise HTTP en clair. La politique s’applique aux applications qui utilisent cette API.

## Connexion TCP en IPv6

Un lanceur qui accorde une capacité `Net` permet à son application d’ouvrir un flux TCP avec `ivos_tcp_socket(net)`. Le SDK C déclare `ivos_connect6(socket, address, port)` et le SDK Rust fournit `libivoire::connect6(socket, &address, port)`. L’adresse comporte 16 octets en ordre réseau et le port est un entier de 1 à 65535. L’application utilise ensuite les mêmes opérations de lecture et d’écriture qu’en IPv4.

Dans le profil bureau, les adresses lien-local utilisent la carte Ethernet active. Un service se met en écoute via l’ABI existante `listen` et `accept`. Le test `python3 -m unittest -v tests.test_connect6` relie deux invités ivOS via un socket Unix privé, établit une connexion vers l’adresse lien-local de l’autre invité et vérifie le contenu de l’écho TCP. [Contrat de l’ABI](../docs/abi/syscalls-v1.md)
