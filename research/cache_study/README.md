# Étude de cache — lot 0

Simulation Python sur l’hôte, indépendante du futur noyau. Bibliothèque standard
uniquement. Environnement de référence : Python 3.14.5 sur macOS ARM64.

Depuis la racine du dépôt :

```sh
python3 -m unittest discover -s tests -v
python3 -m research.cache_study.run --output results/cache-reference
python3 -m research.cache_study.report results/cache-reference/results.json --output docs/research/2026-09-30-cache-reference.md
```

Une exécution rapide des comptes, sans instrumentation hôte :

```sh
python3 -m research.cache_study.run --counts-only --output results/cache-counts
```

Les défauts et empreintes doivent se reproduire ; les temps CPU et allocations
peuvent varier avec l’environnement. Le manifeste précise la révision Git et
l’état modifié du dépôt. Les résultats bruts sont ignorés par Git. Le manifeste
des 13 traces de référence est versionné : une divergence interrompt l’étude.

Configuration : 20 000 lectures, capacités 16/32/64/128/256, cinq graines 0–4
pour les charges aléatoires ; les déterministes sont exécutées une seule fois.
`--length` et `--capacities` permettent des expériences distinctes. Pages de
taille égale, cache vide, lecture absente obligatoirement chargée. MIN connaît
le futur ; il n’est pas utilisable comme politique en ligne. ARC suit la figure 4
FAST 2003 avec adaptations rationnelles exactes. CLOCK marque les insertions et
succès à 1, efface les bits pendant le parcours et avance après remplacement.

Le mélange alterne 64 pages actives et 256 pages nouvelles par période de 320.
Les phases utilisent un tirage uniforme indépendant dans 128 pages, changement
toutes les 2000 lectures et répétition des régions après quatre phases.
L’uniforme tire parmi 512 pages. Chaque tirage utilise `random.Random(seed).randrange`.
Les empreintes SHA-256 portent sur les IDs décimaux suivis chacun d’un saut de
ligne UTF-8. Les empreintes figent cette version du générateur.

Les compteurs logiques de métadonnées décrivent des maxima après accès, pas
des octets, et ne sont pas additifs. L’index temporaire MIN pendant le
prétraitement est couvert par tracemalloc mais pas par ces compteurs.
CLOCK réserve un tableau de cases compté dans « ordre », et ses bits séparément.
La passe CPU inclut validation, construction et instrumentation de comptage ;
la trace est préconstruite. Le pic tracemalloc exclut sa création et n’est pas
la RAM du processus. Trois temps CPU sont descriptifs, sans classement de vitesse.
Les unités temporelles brutes sont des nanosecondes.

Le test oracle explore tous les choix légaux de victime sur toutes les traces
de longueur 0–7 parmi trois pages (3280 traces, 9840 couples avec les capacités
1–3). Il vérifie MIN, sa dominance et la monotonie de LRU/MIN. Les tests
ARC vérifient les ensembles et bornes à chaque accès sur des traces adverses.
Une trace ARC calculée à la main couvre les listes et adaptations, et un test
MIN compare le compactage du tas à l’optimum exhaustif avec un choix de victime.
Les contrôles d’export et d’invariants restent actifs avec `python -O`.

Cette étude n’évalue ni l’énergie, ni le NPU, ni la concurrence, ni les écritures,
ni les applications administratives réelles. La marge à l’oracle ne constitue
pas un gain réalisable par IA. Voir la spécification validée et le rapport.
