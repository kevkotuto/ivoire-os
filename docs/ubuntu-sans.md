# Typographie du bureau ivOS

Le bureau utilise **Ubuntu Sans derivative ivOS**, la version matricielle produite à partir d’Ubuntu Sans de Canonical. Les [métadonnées de la révision retenue](https://github.com/google/fonts/blob/12ce293bf447bd569e0759698bd39d52472fbbaa/ufl/ubuntusans/METADATA.pb) identifient la police et son titulaire. La [licence Ubuntu Font Licence 1.0](https://canonical.com/legal/font-licence) et le crédit sont [inclus avec les atlas](../kernel/assets/desktop-font/LICENCE.txt).

Les caractères du clavier absents de cette version d’Ubuntu Sans sont fournis par Inter 4.1 sous [SIL Open Font License 1.1](../kernel/assets/desktop-font/OFL.txt). Cela concerne 19 glyphes du corps de texte, soit Ḑ ḑ Ḧ ḧ Ḩ ḩ Ṽ ṽ Ẍ ẍ ẗ Ẽ ẽ Ỹ ỹ ← ↑ → ↓. L’installateur du bureau et l’export Raspberry Pi 4 profil bureau emportent les deux notices.

## Reproduction

Les huit fichiers binaires sont versionnés. Le noyau utilise ses atlas locaux sans accès réseau. La régénération ci-dessous s’effectue depuis la racine du projet avec Pillow 12.2.0 et FreeType 2.14.1. Le générateur contrôle le SHA-256 des deux fichiers sources.

```sh
mkdir -p build/iv-font
curl -fsSL 'https://raw.githubusercontent.com/google/fonts/12ce293bf447bd569e0759698bd39d52472fbbaa/ufl/ubuntusans/UbuntuSans%5Bwdth%2Cwght%5D.ttf' -o build/iv-font/UbuntuSans.ttf
curl -fsSL 'https://raw.githubusercontent.com/rsms/inter/v4.1/docs/font-files/InterVariable.ttf' -o build/iv-font/InterVariable.ttf
python3 -m venv build/iv-font/venv
build/iv-font/venv/bin/python -m pip install 'Pillow==12.2.0'
build/iv-font/venv/bin/python tools/build_desktop_font.py build/iv-font/UbuntuSans.ttf
```

## Mesures

| Usage | Taille logique | Graisse | Glyphes par densité |
| --- | ---: | ---: | ---: |
| Légendes | 14 | 425 | 134 |
| Corps | 18 | 400 | 299 |
| Titres | 24 | 525 | 107 |
| Horloge | 64 | 400 | 12 |

Les chiffres de l’horloge ont une largeur fixe. À la densité 2×, « 11:11 » et « 23:45 » occupent chacun 159,5 unités logiques, « Téléchargements » en occupe 107 dans le rail de Navi. Les masques conservent leurs niveaux de gris et leur position par rapport à la ligne de base. Le recadrage supprime les marges transparentes et reporte leur décalage dans les métriques.

| Atlas embarqués | Avant en octets | Après en octets | Gain |
| --- | ---: | ---: | ---: |
| 1× | 67 695 | 65 816 | 1 879 |
| 2×, également utilisés par le profil 3× | 145 108 | 139 368 | 5 740 |

Deux générations consécutives ont produit les mêmes huit SHA-256. Le décodage indépendant des 1 104 entrées a retrouvé les pixels et les avances de FreeType. Ces mesures portent sur les atlas. La taille finale du noyau dépend de l’édition de liens.
