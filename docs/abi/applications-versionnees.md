# Lancer une version installée

Le shell résout `run nom@version` vers `/apps/nom/version/app.ivo`. Le nom commence par un caractère alphanumérique ASCII et peut aussi contenir des points, des tirets et des traits de soulignement. Le nom et la version sont limités à 63 octets chacun.

La version suit la syntaxe SemVer, dont les préversions et les métadonnées de build. Le shell utilise la chaîne entière, octet pour octet. Si le fichier demandé manque, la commande échoue sans chercher une autre version. [Spécification SemVer 2.0.0](https://semver.org/spec/v2.0.0.html)

Deux versions peuvent être installées avec les commandes existantes. Cet exemple copie deux exécutables ARM64 livrés avec Ivoire OS.

```sh
mkdir -p /apps/outil/1.2.3
mkdir -p /apps/outil/2.0.0
cp /bin/hello_exit /apps/outil/1.2.3/app.ivo
cp /bin/false /apps/outil/2.0.0/app.ivo
run outil@1.2.3
run outil@2.0.0
sync
```

Les deux exécutions affichent respectivement `exit status 42` et `exit status 1`. Le code du programme est disponible via `$?`. `sync` enregistre les fichiers sur le disque du système pour le prochain démarrage.

`run /chemin` et `run ./chemin` gardent leur comportement, y compris si le nom du fichier contient `@`. `versions` affiche le catalogue du build du système. Les applications copiées dans `/apps` se lancent par leur version exacte. L’installation reste manuelle. La signature des packages, le contrôle de leur intégrité à l’installation et le port Node.js restent à faire.
