Sunset SSH 0.6.0, licence 0BSD. Code de la crate officielle dont le SHA-256 est
`3b52312b804ac95f10d3963f6ef5889117ad678bd6ce977be4aa4cf491bad78f`.
Le fichier src/runner.rs rend publique la sélection des méthodes d’authentification.
Le serveur termine une commande via `finish_session`, qui émet `exit-status`,
`EOF` et `CLOSE` (RFC 4254 §§5.3 et 6.10). Le fichier src/channel.rs distingue
l’EOF reçu de l’EOF envoyé, pour que la fermeture de stdin par le client laisse
le serveur écrire son résultat.
