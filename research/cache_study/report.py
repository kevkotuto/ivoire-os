"""Render a descriptive Markdown report from verified study results."""

import argparse
import json
from pathlib import Path
import statistics

from .policies import POLICIES
from .run import verify_records
from .workloads import WORKLOADS


def span(values):
    values = list(values)
    return f"{min(values):.2f} / {statistics.median(values):.2f} / {max(values):.2f}"


def decision(records):
    qualified = {}
    for workload, capacity in {(r["workload"], r["capacity"]) for r in records}:
        group = [r for r in records if r["workload"] == workload and r["capacity"] == capacity]
        passed = True
        for trace in {r["trace"] for r in group}:
            values = {r["policy"]: r for r in group if r["trace"] == trace}
            n = values["min"]["references"]
            gap = min(values[p]["misses"] for p in POLICIES if p != "min") - values["min"]["misses"]
            passed &= n > 0 and 100 * gap >= 5 * n
        if passed:
            qualified.setdefault(workload, []).append(capacity)
    candidates = {name: sorted(caps) for name, caps in sorted(qualified.items())
                  if name not in ("uniform", "phases") and len(caps) >= 2}
    if candidates:
        return "targeted", candidates
    if any(len(caps) >= 2 for name, caps in qualified.items() if name in ("uniform", "phases")):
        return "inconclusive", {}
    return "limited", {}


def render(data):
    records = data["records"]
    manifest = data["manifest"]
    verify_records(records, manifest)
    lines = [
        "# Lot 0 — rapport de référence du cache", "",
        "Étude de simulation sur l’hôte : aucun noyau ni modèle IA n’est exécuté.", "",
        f"Python {manifest['python']} · {manifest['system']} {manifest['architecture']}.",
        f"Révision : `{manifest['git']['revision']}` ; arbre modifié : `{manifest['git']['dirty']}`.",
        f"{len(records)} couples trace/capacité/politique ; {manifest['length']} lectures par trace.", "",
        "Les valeurs des tableaux sont minimum / médiane / maximum sur les graines.",
        "Les charges déterministes ont une seule trace. Les taux sont en pourcentage ;",
        "la marge est en points de pourcentage. Le meilleur classique est choisi après",
        "observation, séparément pour chaque trace : ce n’est pas un sélecteur en ligne.", "",
        "| Charge | Capacité | LRU % | CLOCK % | ARC % | MIN % | Marge du meilleur classique |",
        "|---|---:|---:|---:|---:|---:|---:|",
    ]
    for workload in WORKLOADS:
        for capacity in sorted(manifest["capacities"]):
            group = [r for r in records if r["workload"] == workload and r["capacity"] == capacity]
            rates = [span(100 * r["miss_rate"] for r in group if r["policy"] == policy) for policy in POLICIES]
            gaps = []
            for trace in sorted({r["trace"] for r in group}):
                values = {r["policy"]: r["miss_rate"] for r in group if r["trace"] == trace}
                gaps.append(100 * (min(values[p] for p in POLICIES if p != "min") - values["min"]))
            lines.append(f"| {workload} | {capacity} | " + " | ".join(rates) + f" | {span(gaps)} |")
    verdict, candidates = decision(records)
    lines.extend(["", "## Décision expérimentale", ""])
    if candidates:
        lines.append("Le filtre exploratoire de 5 points à au moins deux capacités est franchi par :")
        lines.append("")
        lines.extend(f"- `{name}` : capacités {', '.join(map(str, caps))}." for name, caps in candidates.items())
        lines.extend(["", "Une expérience ciblée de prédiction mérite donc une spécification séparée."])
        if all(r["hits"] == 0 for r in records if r["workload"] in candidates
               and r["capacity"] in candidates[r["workload"]] and r["policy"] != "min"):
            lines.extend(["Sur cette référence, les classiques ont zéro succès dans les cas qualifiants :",
                          "cycles stricts plus longs que le cache. La marge reflète donc leur échec sur",
                          "ces motifs particuliers, pas un gain face à des références déjà efficaces."])
        lines.extend([
                      "La périodicité synthétique peut aussi être exploitée par une heuristique simple ;",
                      "ces résultats ne justifient ni un modèle complexe ni un NPU."])
    elif verdict == "inconclusive":
        lines.append("Seuls les contrôles franchissent le filtre : résultat non concluant pour la prédiction. Obtenir des charges plus pertinentes.")
    else:
        lines.append("Marge limitée selon le filtre fixé : étudier un autre mécanisme mémoire sans imposer une IA.")
    lines.extend(["", "Les charges uniformes et par phases restent des contrôles. Leur marge à MIN",
                  "comprend de la clairvoyance inaccessible pour des tirages indépendants ; elle",
                  "n’est pas une preuve de prédictibilité. Aucune conclusion sur un usage réel",
                  "des administrations ivoiriennes ne découle de ces seules traces synthétiques.", "",
                  "`mixed` provoque volontairement une pollution par parcours de pages nouvelles.",
                  "Un résultat favorable sur ce cas ne suffit pas à représenter un usage réel.", "",
                  "## Défauts obligatoires et métadonnées", "",
                  "Chaque première lecture d’une page impose un défaut (cache vide, aucune anticipation).", "",
                  "| Trace | Pages distinctes / minimum obligatoire de défauts | SHA-256 |",
                  "|---|---:|---|"])
    lines.extend(f"| {trace['name']} | {trace['distinct_pages']} | `{trace['sha256']}` |" for trace in manifest["traces"])
    lines.extend(["", "Maximum des compteurs logiques sur toutes les configurations, après accès.",
                  "Les catégories peuvent représenter les mêmes pages : ne pas les additionner.",
                  "L’index temporaire de prétraitement MIN n’est pas dans ces compteurs ;",
                  "ses allocations et son temps sont inclus dans les passes hôte.", "",
                  "| Politique | Index | Ordre | Fantômes | Bits CLOCK | Prévisions MIN | Priorités MIN |",
                  "|---|---:|---:|---:|---:|---:|---:|"])
    for policy in POLICIES:
        subset = [r for r in records if r["policy"] == policy]
        keys = subset[0]["metadata_peaks"]
        lines.append(f"| {policy} | " + " | ".join(str(max(r["metadata_peaks"][key] for r in subset)) for key in keys) + " |")
    lines.extend(["", "## Coûts du simulateur Python", "",
                  "Ces valeurs décrivent l’implémentation et son instrumentation. Elles ne classent",
                  "pas la vitesse des politiques dans un noyau. CPU : trois passes après échauffement,",
                  "avec prétraitement MIN. Allocations : passe tracemalloc séparée, trace déjà créée.",
                  "La validation de la trace et les compteurs sont inclus dans les temps CPU.",
                  "Le GC est collecté avant la passe et désactivé pendant la passe.", "",
                  "| Politique | Médianes CPU par configuration, ms : min / médiane / max | Pics Python en octets : min / médiane / max |",
                  "|---|---:|---:|"])
    for policy in POLICIES:
        subset = [r for r in records if r["policy"] == policy and r["cpu_median_ns"] is not None]
        if subset:
            lines.append(f"| {policy} | {span(r['cpu_median_ns'] / 1e6 for r in subset)} | {span(r['python_peak_bytes'] for r in subset)} |")
        else:
            lines.append(f"| {policy} | non mesuré | non mesuré |")
    lines.extend(["", "Les exports JSON et CSV contiennent les trois temps bruts, les comptes exacts,",
                  "les capacités et les empreintes. MIN domine les classiques et LRU/MIN sont",
                  "monotones sur toutes les capacités exportées : vérification automatique avant export.",
                  "Les limites du modèle excluent écritures, compression, concurrence et coûts matériels.",
                  "Aucun gain macOS/Windows/Linux, aucune consommation énergétique ni économie de RAM",
                  "du futur OS n’est mesuré ici.", ""])
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    report = render(json.loads(args.input.read_text()))
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(report)


if __name__ == "__main__":
    main()
