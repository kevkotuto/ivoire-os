# Horizon, le navigateur compagnon d’ivOS

Sur Mac, Horizon ouvre une fenêtre de Chromium ou de Google Chrome avec un profil dédié et une page de départ locale. Il garde la barre d’adresse, les onglets et les outils d’accessibilité du navigateur installé. Cette première version permet de tester le parcours Web d’ivOS sans télécharger une seconde copie du moteur.

## Lancement

Depuis la racine du projet, avec Python 3 sur macOS et Chromium ou Google Chrome installé dans /Applications, choisissez une commande.

```sh
python3 -m tools.ivos_browser
python3 -m tools.ivos_browser --private
python3 -m tools.ivos_browser https://fr.wikipedia.org/
python3 -m tools.ivos_browser --check
```

Pour une installation autonome, conservez `ivos_browser.py` et `ivos_browser_home.html` côte à côte. La commande `python3 ivos_browser.py` fonctionne depuis le dossier qui contient ces fichiers.

La page d’accueil accepte une adresse HTTPS ou un nom de domaine. Elle envoie une recherche à DuckDuckGo lorsque vous la validez. Les liens des favoris restent modifiables depuis l’accueil en ajoutant ou en retirant des entrées. Le bouton en haut à droite change le thème. Le raccourci ⌘L active la barre d’adresse du navigateur. Le raccourci ⌘T ouvre l’onglet standard de Chromium. Relancez Horizon pour retrouver l’accueil ivOS dans une nouvelle fenêtre.

## Données et limites

- Le [profil Chromium](https://chromium.googlesource.com/chromium/src/+/main/docs/user_data_dir.md) est dans `~/Library/Application Support/ivOS/Horizon` avec permissions 700. Le lanceur refuse les liens symboliques sur les dossiers ivOS et Horizon. Les cookies et l’historique résident côté Mac. Les favoris de la page et son thème utilisent le stockage local de cette page. Déplacer le fichier HTML peut donc changer la liste visible.
- La page locale se suffit à elle-même. Aucun CDN, serveur local ou port de débogage n’est requis. Le lanceur ne désactive ni la sandbox ni les protections TLS. Il demande une enveloppe de 64 Mio pour le cache disque HTTP et désactive la synchronisation du profil. La taille totale du profil et la mémoire des onglets peuvent dépasser cette valeur.
- Le contrôle HTTPS concerne l’adresse transmise au lanceur et les liens saisis dans la page Horizon. Le navigateur reste libre de ses navigations ultérieures. Les téléchargements utilisent les réglages du Mac.
- Blink, V8, les processus de rendu, l’accès réseau et l’accélération graphique s’exécutent sur macOS. Le bureau QEMU ne fournit pas les interfaces nécessaires à un port natif de Chromium. L’isolation du profil ne confine pas le navigateur à la VM. Aucune promesse de débit, d’accélération par le GPU invité ou d’économie de mémoire n’a été mesurée.

## Vérification

```sh
python3 -m unittest -v tests.test_ivos_browser
```

Le 13 décembre 2026, les quatre tests ont réussi sur le Mac avec Google Chrome 158.0.8127.108. Les essais en [mode sans fenêtre](https://developer.chrome.com/docs/chromium/headless) utilisent des profils temporaires et ne visitent aucun site externe. Ils vérifient le chargement du JavaScript, la construction des recherches, le refus de schémas invalides, le changement de thème et la création puis la suppression d’un favori. Les contrôles Python vérifient les arguments du lanceur, l’isolation du profil et l’empreinte du script dans la politique de contenu. Le rendu a également été inspecté en 1 280 × 800 et 550 × 750. Ces essais ne couvrent ni la navigation distante ni les performances sur le matériel cible.
