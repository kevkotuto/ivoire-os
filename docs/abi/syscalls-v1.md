# ABI des appels système — v1 (lot 7.3a)

Version exposée : `abi_version() == 1`. Les numéros et codes d'erreur ci-dessous sont **figés** ; toute extension prend un
numéro nouveau ou une version nouvelle, jamais un numéro existant.

## Convention

- Instruction `svc #0` (tout autre immédiat → `-ENOSYS`). Numéro dans `x8`, pris en **64 bits complets** (pas de troncature à 32 bits).
- Arguments `x0..x5`, résultat dans `x0`. Tous les autres registres (y compris `v0..v31`, interdits) sont **préservés**.
- Résultat : valeur `>= 0` (interprétée par l'appel, 64 bits non signés pour `clock_ticks`) ou `-errno` (valeur en `-4095..-1` vue en signé).
- **Aucun effet visible avant le succès** d'un appel, ou succès partiel documenté (`write`).

## Appels

| N° | Nom | Arguments | Résultat |
|---|---|---|---|
| 0 | `exit(code)` | `x0` = code (32 bits bas) | ne revient pas |
| 1 | `yield()` | — | 0 |
| 2 | `getpid()` | — | identifiant du processus (**réutilisable**, jamais une autorité) |
| 3 | `clock_ticks()` | — | ticks du scheduler (10 ms) depuis le démarrage de l'horloge |
| 4 | `write(handle, ptr, len)` | capacité Console (droit `WRITE`) | octets écrits (≤ 256) ou `-errno` |
| 5 | `abi_version()` | — | 1 |
| 6 | `cap_dup(handle, rights)` | droit `DUP` sur `handle` | nouveau handle ou `-errno` |
| 7 | `cap_close(handle)` | — | 0 ou `-errno` |
| 8 | `brk(addr)` | — | nouvelle borne du tas ou `-errno` |
| 9 | `spawn(spawner, program_id, caps_ptr, count)` | capacité Spawner (droit `SPAWN`) ; `count <= 4` paires `(handle, rights)` de 2 × u64 | handle Process (`WAIT|KILL|DUP`) ou `-errno` |
| 10 | `wait(handle, status_ptr)` | droit `WAIT` ; `status_ptr` peut valoir 0 | 0 (statut écrit en 8 octets) ou `-errno` ; **bloque** si le processus tourne |
| 11 | `kill(handle)` | droit `KILL` | 0 (idempotent) ou `-errno` |
| 12 | `sleep_until(tick_absolu)` | échéance absolue en ticks (10 ms) | 0 ; `-ENODEV` si aucun tick ne tourne ; bloque avec redémarrage |
| 13 | `pipe(out_ptr)` | `out_ptr` : 16 octets inscriptibles | 0 ; écrit `[handle_lecture, handle_écriture]` (2 × u64) ou `-errno` |
| 14 | `read(handle, ptr, len)` | droit `READ` sur un pipe ; `len` ramené à 256 | octets lus, 0 = fin de fichier, ou `-errno` ; **bloque** si le pipe est vide et a des écrivains |
| 15 | `openat(dir, path, len, flags)` | capacité répertoire (`READ`, + `WRITE` pour créer/tronquer) ; chemin ≤ 255 octets | handle fichier/répertoire ; droits = ceux demandés ∩ ceux du répertoire (+ `DUP` hérité) |
| 16 | `pread(h, ptr, len, off)` | droit `READ` | octets lus (≤ 256), 0 = fin |
| 17 | `pwrite(h, ptr, len, off)` | droit `WRITE` | octets écrits (≤ 256) |
| 18 | `fstat(h, out)` | — | 0 ; écrit `[type (1 fichier, 2 répertoire), taille, liens]` |
| 19 | `readdir(dir, index, out)` | droit `READ` | longueur du nom (0 = fin) ; écrit 64 octets de nom + type |
| 20 | `mkdir(dir, path, len)` | `READ|WRITE` | 0 |
| 21 | `unlink(dir, path, len)` | `READ|WRITE` | 0 (un répertoire doit être vide ; un fichier ouvert survit) |
| 22 | `ftruncate(h, size)` | droit `WRITE` | 0 |
| 23 | `spawn_file(spawner, file, caps, n)` | fichier avec `READ|EXEC` | handle Process, comme `spawn` |
| 24 | `socket(net, 1)` | capacité Net (`NET`) | handle socket TCP (`READ|WRITE|DUP`) |
| 25 | `listen(sock, port)` | `WRITE` | 0 ; 32 écouteurs par port (`-EADDRINUSE` si pris) |
| 26 | `accept(sock)` | `READ` | nouveau handle socket ; **bloque** |
| 27 | `connect(sock, ipv4_u32, port)` | `WRITE` | 0 ; **bloque** ; `-ECONNREFUSED` |
| 28 | `try_wait(h, status_ptr)` | droit `WAIT` | 0 + statut, ou `-EAGAIN` si le processus tourne |
| 29 | `fsync(h)` | droit `WRITE` sur un nœud | génération écrite sur le disque, ou `-errno` |
| 30 | `sysinfo(out)` | aucune | 0 ; écrit 8 × u64 : frames libres/totales, threads, processus, pipes, sockets, nœuds, ticks |
| 31 | `task_snapshot(out, len)` | zone inscriptible de 128 octets, `len >= 128` | 0 ; copie un instantané public, ou `-errno` |
| 32 | `volume_eject(h)` | capacité du volume de laboratoire avec le droit `EJECT` (256) | 0 après révocation globale ou `-errno`. Les anciens accès à ce volume renvoient `-ENODEV`. |
| 33 | `volume_export(h, op)` | `op=0` avec une capacité de volume inscriptible, `op=1` avec le handle exclusif reçu | Ouvre une session exclusive ou en confirme la fin après synchronisation. `-EAGAIN` si un autre export détient déjà le volume. |
| 34 | `getrandom(out, len)` | tampon inscriptible de `min(len, 256)` octets | 1 à 256 octets, 0 si `len=0`, `-EAGAIN` si une lecture est en attente, `-ENODEV` sans source, `-EFAULT` si le tampon est invalide |
| 35 | `admin_ssh_config(h, out, len)` | profil `ssh-admin`, capacité de configuration avec `READ`, tampon inscriptible de 320 octets, `len=320` | 320 ou `-errno` |
| 36 | `language(op, root)` | opération de langue, capacité racine pour les changements système | identifiant de langue ou `-errno` |
| 37 | `ivlib_symbol(file, name, len)` | capacité de fichier avec `READ|EXEC`, nom ASCII de 1 à 63 octets | adresse EL0 positive d’une fonction du profil ivlib v1, ou `-errno` |
| 38 | `connect6(sock, ipv6_ptr, port)` | socket avec `WRITE` | TCP IPv6 sur l’interface active du profil bureau. Adresse binaire de 16 octets en ordre réseau, port 1 à 65535. Bloque pendant la connexion, renvoie 0 en cas de succès. `-EFAULT` si l’adresse est illisible, `-EINVAL` pour une destination non spécifiée ou multicast, `-ENOSYS` si le profil ne prend pas en charge IPv6. |
| 36 et au-delà | **réservés** | | `-ENOSYS` |
| `0x100` et au-delà | **hors ABI** : appels de test du noyau, jamais servis hors auto-test | | `-ENOSYS` |

### Instantané des tâches ARM64

`task_snapshot` copie exactement 128 octets. Les 64 premiers reprennent les huit
compteurs de `sysinfo` en ordre little-endian. Le compteur « processus » de
`sysinfo` compte les entrées occupées de la table, y compris les processus
terminés encore référencés. Le compteur « threads » inclut les threads noyau.

Les 64 octets suivants représentent les états publics des processus utilisateurs,
indexés par l'identifiant réutilisable de `getpid()`. Les valeurs sont 0 pour
absent, 1 pour prêt, 2 pour en cours, 3 pour bloqué et 4 pour endormi. Les états
des threads noyau et des processus terminés ont la valeur 0. Le prototype
mono-compte expose uniquement ces identifiants et états. Les actions sur un
processus continuent de requérir une capacité Process du droit correspondant.

L'appel ne bloque pas et ne réserve aucune mémoire dynamique. Un tampon trop
court donne `-EINVAL`. Une zone non inscriptible donne `-EFAULT`. Sur un noyau
antérieur, le numéro renvoie `-ENOSYS` et les appels de la v1 restent disponibles.

### Ordre des contrôles de `write`

1. `handle` (64 bits : un bit au-dessus du bit 31 → `-EBADF`), 2. droit `WRITE` et type Console, 3. `len` ramené à `min(len, 256)`,
4. copie des octets depuis le processus (toute la plage ramenée, jamais plus de 256 octets), 5. sortie. `len = 0` renvoie 0 sans lire le pointeur.
`len` plus grand que 256 est un **succès court** (256), jamais une erreur ; la faute n'est évaluée que sur les 256 premiers octets.
La sortie est filtrée : seuls les octets ASCII imprimables, `\n` et `\t` passent, le reste devient `?` ; chaque ligne reçoit le préfixe `[pid] `
(un processus ne peut forger ni une ligne du noyau ni un marqueur de test).

### `spawn`, `wait`, `kill`

- `spawn` : **aucun effet avant le succès** (validation complète, puis chargement, puis création, puis capacité du parent). Ordre des contrôles : handle Spawner (`-EBADF` / `-EPERM`) →
  budget du parent (`-EAGAIN` s'il est épuisé ; **un enfant terminé ne rend pas son budget**) → place libre dans la table du parent (`-EMFILE`) → liste de capacités (`-EFAULT`, `-EBADF`, `-EINVAL`, `-EPERM`) → programme (`-EINVAL`) → mémoire (`-ENOMEM`).
  Chaque capacité transmise doit porter `DUP` et ses droits ne peuvent qu'être réduits (`-EPERM` sinon) ; le fils ne reçoit **que** ces capacités (handles `(1 << 16) | i`, dans l'ordre). Le budget du fils est la moitié de ce qui reste au parent (`reste / 2`) : la récursion est bornée.
- Le programme est désigné par un numéro de la table du noyau (`programs.rs`) : 0 `hello_exit`, 1 `child_probe`, 2 `yield_then_exit`, 3 `spin`, 4 `wait_cap0`, 5 `recurse`. Un système de fichiers le remplacera.
- `wait` : le statut est `exit(code)` (32 bits signés) ou `KILL_TAG | classe` (`KILL_TAG = 1 << 40`, classe `0x200` = tué par `kill`). Il reste lisible, autant de fois qu'on veut, **jusqu'à la fermeture de la dernière capacité** vers le processus.
  Un seul attendeur à la fois par processus (`-EAGAIN` pour un second). Attendre sa propre capacité → `-EINVAL`. Si le processus tourne encore, l'appelant est **parqué** et l'appel **redémarre** au réveil : `ELR` est reculé sur le `svc`, `x0..x5` sont intacts, `x0` n'est écrit qu'en cas de succès.
  Un `status_ptr` invalide donne `-EFAULT` sans rien consommer.
- `kill` : pose un drapeau consulté juste avant que le processus ne repasse en EL0 (un processus prêt, préempté ou réveillé meurt avant d'exécuter une instruction de plus) ; un processus **parqué** dans `wait` est réveillé pour mourir tout de suite.
  Les ressources (mémoire, tables, capacités, références) sont libérées à ce moment. Un processus peut se tuer lui-même.
- Identité : un handle Process désigne `(emplacement, numéro de série)`, **jamais un identifiant de thread** : un handle gardé après la fin du processus et la réutilisation de l'emplacement ne désigne jamais un autre processus (`-EBADF`).
  Un processus que plus personne ne désigne (« orphelin ») est libéré dès qu'il sort ; un enfant dont le parent est mort continue et se nettoie seul.

### Système de fichiers, sockets, persistance

- Chemins relatifs à une **capacité répertoire** : `..` refusé (`-EINVAL`), un chemin absolu est relatif à la capacité. Flags d'`openat` : `WRITE=1`, `READ=32`, `EXEC=64`, `CREATE=0x100`, `TRUNC=0x200`, `DIR=0x400`, `EXCL=0x800`. Une capacité ne donne jamais plus de droits qu'elle n'en a ; `DUP` se transmet seulement s'il est présent sur le répertoire.
- Le système de fichiers est en mémoire, restauré au démarrage depuis le dernier cliché valide du second disque (`/bin` toujours reconstruit depuis les programmes du noyau). `fsync` écrit un nouveau cliché (CRC, deux générations alternées) : jamais d'état intermédiaire visible après coupure.
- Sockets : lecture/écriture par `read`/`write` (≤ 256 octets par appel) ; fin de fichier = 0 ; `-ECONNRESET`, `-EPIPE`, `-ENOTCONN` selon l'état. Réseau statique 10.0.2.15/24, passerelle 10.0.2.2.
- **Budget d'enfants** : il borne les enfants **vivants** ; un enfant qui se termine rend sa place à son parent.

### Aléa

`getrandom` ne bloque jamais et peut livrer moins d’octets que demandé.
L’appelant doit avancer dans le tampon du nombre retourné et attendre avant de réessayer après `-EAGAIN`.
L’appel retourne `-EIO` si le périphérique échoue et `-ENOMEM` si le noyau ne peut pas allouer le tampon DMA.
En QEMU, la confiance dans l’aléa dépend de celle accordée à l’hôte et au périphérique virtio-rng attaché.
Le noyau ne synthétise aucun octet en l’absence de cette source.

### Configuration SSH

Le noyau remet la capacité avec `READ|DUP` au service `sshd` incorporé. Seul le
programme incorporé `ssh_session` peut la recevoir par `spawn`, avec `READ`.
Le syscall retourne `-EBADF` pour un handle absent ou de type incompatible,
`-EPERM` sans `READ`, `-EINVAL` pour une longueur autre que 320, et `-EFAULT`
pour une destination inaccessible. L’appel renvoie `-ENOSYS` sans le profil.

### Pipes

- `pipe` : le bout lecture porte `READ|DUP`, le bout écriture `WRITE|DUP` ; rien n'est créé si le pointeur n'est pas inscriptible (`-EFAULT`) ou s'il manque deux places dans la table (`-EMFILE`). 16 pipes de 4 Kio au plus (`-ENOMEM`).
- `write` sur un pipe (droit `WRITE`) : écrit ce qui tient (succès court, au plus 256 octets par appel) ; pipe plein avec lecteurs → l'appelant est **parqué** et l'appel redémarre ; plus aucun lecteur → `-EPIPE` (pas de signal).
- `read` : renvoie ce qui est disponible ; pipe vide avec écrivains → parqué, appel redémarré ; plus d'écrivain et tampon vide → 0 (fin de fichier, stable). La destination est vérifiée **avant** de consommer quoi que ce soit.
- Un bout est une **capacité** : le compte de lecteurs/écrivains suit les droits `READ`/`WRITE` de chaque capacité (duplication, transmission par `spawn`, fermeture, fin du processus). Le dernier bout libère le pipe ; la disparition du dernier écrivain réveille les lecteurs bloqués (fin de fichier), celle du dernier lecteur réveille les écrivains (`-EPIPE`).
  Un processus qui garde une copie d'un bout empêche la fin de fichier : un pipeline ferme ses propres copies après `spawn`.

### `brk`

`brk(0)` renvoie la borne courante ; `brk(a)` avec `courante <= a <= limite` renvoie `a` et mappe les pages manquantes, **remises à zéro** ;
`a < courante` → `-EINVAL` (pas de réduction) ; `a > limite` ou mémoire épuisée → `-ENOMEM` (la borne ne bouge pas, les pages déjà mappées restent au processus et sont reprises
par le prochain appel). Le tas commence à la première page après l'image, mesure au plus 256 pages et n'atteint jamais la pile ni sa garde de 1 Mio.

## Capacités

- Un handle est un entier **32 bits** `génération << 16 | index` (génération ≥ 1, jamais 0). Une génération ne boucle jamais : un emplacement dont le compteur est épuisé est **retiré** de la table.
- Les capacités initiales d'un processus occupent les emplacements `0..n` dans l'ordre où elles ont été données : handle `n°i = (1 << 16) | i`. Un processus sans capacité n'a aucune autorité (pas de console ambiante).
- Droits : `WRITE = 1`, `WAIT = 2`, `KILL = 4`, `DUP = 8` ; un droit n'a de sens que pour certains objets (Console : `WRITE|DUP`, Process : `WAIT|KILL|DUP`) et les autres bits sont retirés à l'insertion.
- `cap_dup` ne peut qu'**enlever** des droits ; il faut `DUP` sur la source. 32 emplacements par processus. `rights` est un masque 32 bits : un bit haut → `-EINVAL`.

## Codes d'erreur

| errno | Valeur | Cas |
|---|---|---|
| `EPERM` | 1 | capacité valide mais droit absent ; duplication qui accroîtrait les droits |
| `EBADF` | 9 | handle inconnu, fermé, périmé, forgé, ou désignant un autre type d'objet |
| `ECHILD` | 10 | réservé (7.3b) |
| `EAGAIN` | 11 | réservé (7.3b) |
| `ENOMEM` | 12 | plus de mémoire, tas au maximum |
| `EFAULT` | 14 | pointeur ou plage hors du processus, ou non lisible |
| `EPIPE` | 32 | écriture dans un pipe sans lecteur |
| `EINVAL` | 22 | argument hors bornes (`rights` > 32 bits, `brk` en dessous de la borne courante) |
| `EMFILE` | 24 | table de capacités pleine |
| `ENOENT` | 2 | nom absent |
| `EIO` | 5 | erreur disque |
| `EEXIST` | 17 | existe déjà |
| `ENODEV` | 19 | pas de périphérique / pas de tick |
| `ENOTDIR` / `EISDIR` | 20 / 21 | mauvais type de nœud |
| `ENOSPC` | 28 | plus de place (nœuds, octets, disque) |
| `ENOTEMPTY` | 39 | répertoire non vide |
| `EADDRINUSE` | 98 | port déjà écouté |
| `ECONNRESET` / `ENOTCONN` / `ECONNREFUSED` | 104 / 107 / 111 | état de la connexion |
| `ENOSYS` | 38 | numéro inconnu, réservé ou immédiat `svc` non nul |

## Limites connues

Monoprocesseur : validation d'un handle puis usage sont sans course parce que les IRQ sont masquées dans le noyau ; avec plusieurs cœurs il faudra des références prises sous verrou.
`write` émet jusqu'à 256 octets par UART à interrogation, IRQ masquées (≈ 22 ms de latence IRQ à 115 200 bauds sur un vrai PL011) : durée à mesurer avant d'élargir.


### Écriture sur le troisième disque de laboratoire

Le profil `lab-volume-write` et un disque inscriptible prenant en charge `FLUSH` permettent au serveur de déléguer l’export au programme incorporé `exporter`. La capacité exclusive reçue par `volume_export(h, 0)` accepte `pread`, `fstat`, `pwrite` (un secteur complet de 512 octets, aligné) et `fsync`. Elle ne peut être dupliquée ni transmise. Pendant l’export, les lectures concurrentes et l’éjection renvoient `-EAGAIN`. L’application resynchronise avec `volume_export(h, 1)` puis ferme la capacité. Une fermeture ou la mort du processus après une tentative d’écriture et avant confirmation rend le volume inaccessible jusqu’au prochain démarrage.

## Langue du système et des processus

L’appel `SYS_LANGUAGE` (36) utilise `x0` pour l’opération. Le résultat positif indique la langue effective, 1 pour l’anglais et 2 pour le français. L’opération 0 lit la langue du processus, 1 et 2 choisissent une langue pour ce processus, 3 le rattache au défaut système et 4 lit le défaut système. Les opérations 5 et 6 enregistrent respectivement l’anglais et le français et demandent une capacité sur le répertoire racine avec droit d’écriture dans `x1`. Une erreur renvoie un errno négatif. Le réglage de session est hérité par les programmes lancés. Le défaut est chargé depuis `/etc/langue` sur le volume natif. Les codes numériques et les formats de données sont indépendants de la langue.


## Bibliothèques ivlib

Une première résolution réussie installe la page de code du module dans l’espace d’adressage du processus. L’adresse renvoyée reste valide jusqu’à la fin du processus. À chaque résolution le noyau vérifie les droits de la capacité de fichier. Un fichier ou un format incompatible renvoie `-EINVAL`, une fonction absente `-ENOENT`, un tampon de nom inaccessible `-EFAULT` et un manque de place pour le module `-ENOMEM`. Les métadonnées sont bornées et l’espace mappé reste en lecture et exécution. [Profil ivlib v1 et exemple C](../../sdk/README.md)
