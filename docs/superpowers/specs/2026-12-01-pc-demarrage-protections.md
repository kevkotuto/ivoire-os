# Premier démarrage PC d’Ivoire OS

Le fondateur a retenu le 1er décembre 2026 le démarrage et les protections sur les deux architectures. Les deux images commencent dans une entrée Multiboot 1 en mode protégé. Le profil x86 conserve le mode 32 bits et utilise PAE. Le profil x86-64 passe en mode long et utilise une pagination à quatre niveaux. Les deux demandent PAE, les MSR et NX. Les processeurs sans ces capacités doivent s’arrêter avec un motif observable. Le parc physique reste à inventorier.

Le code est en lecture/exécution, les données et la pile en lecture/écriture sans exécution. La page nulle et une page sous la pile sont absentes. La protection superviseur en écriture est active. La table des pages ne couvre que l’image nécessaire. Le même test de démarrage doit exercer les droits réels et vérifier l’adresse et la cause de chaque faute. Le banc hôte valide l’ordre des résultats et la sortie du processeur invité. Un démarrage incomplet ou une expiration du délai échouent.

Ce lot couvre le processeur d’amorçage sous QEMU PC. Les interruptions périphériques, les processus utilisateur, les pilotes PC, le démarrage UEFI vérifié et les essais sur le parc physique suivent dans des lots distincts. Le chemin ARM64 reste la référence pour les services déjà développés. Le profil x86-64 doit parvenir à exécuter du code en mode 64 bits même si l’enveloppe Multiboot est un ELF32.

La réalisation s’appuie sur [GNU Multiboot](https://www.gnu.org/software/grub/manual/multiboot/multiboot.html) et [manuel de programmation système AMD64](https://www.amd.com/content/dam/amd/en/documents/processor-tech-docs/programmer-references/24593.pdf).
