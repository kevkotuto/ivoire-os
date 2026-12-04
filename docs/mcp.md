# Piloter une VM ivOS depuis un client MCP

Le pont local utilise le SDK Python MCP en stdio. La VM et le client MCP tournent sur le même hôte. Le client voit les pixels de l’invité et lit les compteurs publiés par le noyau ARM64. La session ivOS conserve son écran de connexion. Les touches, les clics et leurs effets sont visibles dans le bureau.

Depuis le dépôt, installer les dépendances dans un environnement Python et préparer l’instance.

```sh
python3 -m venv build/mcp-env
build/mcp-env/bin/pip install 'mcp==1.26.0'
python3 -m tools.desktop --install build/desktop/instance
python3 build/desktop/instance/desktop_launcher.py --mcp
```

Dans un client MCP, utiliser cette configuration en remplaçant `/chemin/ivoire-os` par le chemin absolu du dépôt.

```json
{
  "mcpServers": {
    "ivos": {
      "command": "/chemin/ivoire-os/build/mcp-env/bin/python",
      "args": ["-m", "tools.ivos_mcp", "--instance", "/chemin/ivoire-os/build/desktop/instance", "--control"],
      "env": {"PYTHONPATH": "/chemin/ivoire-os"}
    }
  }
}
```

| Outil | Résultat |
| --- | --- |
| `kernel_status` | État de la VM et compteurs du pilote d’entrée ivOS |
| `processes` | PID, état et horodatage de l’échantillon publié par l’ordonnanceur |
| `screen` | Capture PNG native de l’invité |
| `press` | Touche ou combinaison de touches du clavier virtio |
| `click` | Clic gauche aux coordonnées normalisées de l’écran entre 0 et 1 |

Omettre `--control` côté client pour exposer uniquement les outils d’observation. Le lancement ordinaire de la VM laisse le pont désactivé. L’option `--mcp` ouvre un socket Unix QMP privé dans le dossier de l’instance. Tout processus du compte hôte qui accède directement au socket dispose des droits du moniteur QEMU. Réinstaller le noyau avec la VM arrêtée pour conserver la correspondance entre ses symboles et la mémoire de l’invité.
