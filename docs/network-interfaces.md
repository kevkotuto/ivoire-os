# Cartes Ethernet et priorité de sortie

Sur la machine ARM64 QEMU virt, ivOS énumère les cartes Ethernet virtio-mmio dans l’ordre de déclaration de QEMU. La première s’appelle `eth0`. Chaque carte possède sa propre adresse MAC et ses propres files de réception et d’émission.

Les piles IPv4 et IPv6 du bureau utilisent la même liaison active. La préférence de l’utilisateur est enregistrée par adresse MAC dans `/etc/network-uplink` (six octets). Elle retrouve la même carte après un changement de position. Deux cartes doivent avoir des adresses MAC distinctes.

Lorsque plusieurs cartes sont présentes, le noyau relit leur porteuse toutes les 250 ms. Il choisit la carte préférée si sa porteuse est active, puis la première autre carte dont la porteuse est active. Si aucune carte ne confirme de porteuse, il peut choisir une carte dont le pilote ignore l’état. Si toutes signalent une liaison coupée, il conserve la dernière interface en attendant le retour d’une liaison. Le retour de la carte préférée rétablit la priorité.

Un changement de liaison renouvelle le contexte Ethernet et IPv4 et le cache de voisinage. Les services en écoute conservent leurs sockets. Une connexion TCP existante peut expirer si le nouveau chemin ou la nouvelle adresse IP ne permet plus de joindre son correspondant.

| Fonction | Prise en charge dans ce profil |
| --- | --- |
| Ethernet | Inventaire des cartes VirtIO et choix d’une interface IPv4 active. |
| Secours de liaison | Basculement sur perte de porteuse. Une panne en amont du modem peut laisser la porteuse active. |
| Plusieurs sorties WAN | Les segments peuvent correspondre à des accès distincts. Un seul transporte le trafic IPv4 à la fois. |
| Agrégation | Le pilote ne répartit pas les flux entre cartes. LACP demande une implémentation et un équipement partenaire. |
| Pont Ethernet | Le pilote ne programme pas le mode promiscuité ni le transfert des trames entre ports. |
| Partage de connexion | Le noyau n’implémente ni relais IPv4, ni traduction NAT entre interfaces. |
| Wi-Fi | Aucun pilote radio 802.11 pour détecter les bandes, les canaux ou les points d’accès. |
| VPN | Aucune interface de tunnel ni moteur WireGuard ou IPsec dans ce profil. Un proxy applicatif utilise la route IPv4 sélectionnée. |

Les applications du profil bureau peuvent se connecter en TCP IPv6 avec `connect6` sur la carte active. Deux invités reliés via un socket Unix vérifient le trafic en adresse lien-local. [ABI des sockets](abi/syscalls-v1.md)

Le test `python3 -m unittest -v tests.test_network_priority` utilise deux réseaux QEMU restreints. Les redirections TCP sont liées à la boucle locale. Le test vérifie une réponse écho via la MAC enregistrée, puis la même opération sur la carte de secours après coupure et sur la préférée après rétablissement.

Les fonctions VirtIO `CTRL_VQ` et `CTRL_RX` permettent au pilote d’envoyer la commande qui active la réception en mode promiscuité. La prise en charge d’un pont devra aussi traiter les trames entrantes et sortantes sur les deux cartes. [Spécification OASIS VirtIO 1.2, section 5.1.6.5](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html)

Dans le Terminal du bureau, `netinfo` affiche les cartes Ethernet détectées, leur porteuse et les compteurs de trames de la carte active. `dns nom` demande un enregistrement A et `dns6 nom` demande un enregistrement AAAA au résolveur configuré. Le type AAAA indique la famille de l’adresse recherchée. Le transport vers un résolveur IPv4 reste en IPv4.
