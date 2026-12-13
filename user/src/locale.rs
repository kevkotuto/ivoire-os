//! Process-local selection for messages intended for people. Programs inherit
//! their launching process's selection. Keep protocol fields and data out of
//! this catalog.

#[repr(u64)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Language {
    English = 1,
    French = 2,
}

fn decode(result: i64) -> Language {
    match result {
        2 => Language::French,
        _ => Language::English,
    }
}

pub fn language() -> Language {
    decode(super::syscall1(super::SYS_LANGUAGE, 0))
}

pub fn system_language() -> Language {
    decode(super::syscall1(super::SYS_LANGUAGE, 4))
}

pub fn follow_system_language() -> bool {
    matches!(super::syscall1(super::SYS_LANGUAGE, 3), 1 | 2)
}

pub fn set_system_language(root: u64, language: Language) -> bool {
    let request = 4 + language as u64;
    super::syscall2(super::SYS_LANGUAGE, request, root) == language as i64
}

pub fn set_language(language: Language) -> bool {
    super::syscall1(super::SYS_LANGUAGE, language as u64) == language as i64
}

/// Translate a recognized human-readable diagnostic. Pass only message text,
/// excluding command names, paths, data, and machine-readable output.
pub fn message(original: &[u8]) -> &[u8] {
    if language() == Language::French {
        french(original)
    } else {
        original
    }
}

fn french(original: &[u8]) -> &[u8] {
    // A byte-slice match generated tens of KiB of comparisons in each
    // executable. Diagnostics are cold, so share one loop over literal pairs.
    macro_rules! catalog {
        ($($key:literal => $value:expr,)*) => {
            &[$(($key as &[u8], $value as &[u8])),*]
        }
    }
    static MESSAGES: &[(&[u8], &[u8])] = catalog! {
        // Errno messages printed by the shell and the base utilities.
        b"error" => b"erreur",
        b"no such file or directory" => "aucun fichier ou dossier de ce nom".as_bytes(),
        b"permission denied" => "permission refusée".as_bytes(),
        b"bad file" => b"descripteur de fichier invalide",
        b"file exists" => "le fichier existe déjà".as_bytes(),
        b"not a directory" => "ce chemin ne mène pas à un dossier".as_bytes(),
        b"is a directory" => "ce chemin mène à un dossier".as_bytes(),
        b"invalid argument" => b"argument invalide",
        b"too many open files" => b"trop de fichiers ouverts",
        b"no space left" => b"espace insuffisant",
        b"directory not empty" => b"le dossier contient encore des fichiers",
        b"resource temporarily unavailable" => b"ressource temporairement indisponible",
        b"out of memory" => "mémoire insuffisante".as_bytes(),
        b"bad address" => b"adresse invalide",
        b"broken pipe" => "tube fermé".as_bytes(),
        b"operation not implemented" => "opération non implémentée".as_bytes(),
        b"address already in use" => "adresse déjà utilisée".as_bytes(),
        b"connection refused" => "connexion refusée".as_bytes(),
        b"not connected" => b"connexion inactive",

        // The shell's diagnostics do not include the command, path, or argument itself.
        b"password: " => b"mot de passe : ",
        b"denied\n" => "accès refusé\n".as_bytes(),
        b"ivoire shell (not secure: clear text, one shared account). Type help.\n" => {
            "Shell Ivoire (non sécurisé : échange en clair, compte partagé). Tapez help.\n"
                .as_bytes()
        },
        b"sh: NUL byte in the line, closing the session\n" => {
            "sh: octet NUL dans la ligne, fermeture de la session\n".as_bytes()
        },
        b"sh: line too long, closing the session\n" => {
            b"sh: ligne trop longue, fermeture de la session\n"
        },
        b"error " => b"erreur ",
        b"usage: see help\n" => b"utilisation : voir help\n",
        b"usage: lang [fr|en]\n" => b"utilisation : lang [fr|en]\n",
        b"usage: lang --system [fr|en] | lang --default\n" => {
            b"utilisation : lang --systeme [fr|en] | lang --defaut\n"
        },
        b"System language: " => "Langue du système : ".as_bytes(),
        b"cannot save the system language\n" => {
            "impossible d’enregistrer la langue du système\n".as_bytes()
        },
        b"cannot set the language\n" => b"impossible de changer la langue\n",
        b"Language: en\n" => b"Langue : fr\n",
        b"bye\n" => b"Au revoir\n",
        b"exit status " => b"code de sortie ",
        b"synced generation " => "génération synchronisée ".as_bytes(),
        b"usage: ejecter @volume\n" => b"utilisation : ejecter @volume\n",
        b"volume ejected\n" => "volume éjecté\n".as_bytes(),
        b"laboratory volume unavailable\n" => b"volume de laboratoire indisponible\n",
        b"usage: run <name>@<exact version>" => b"utilisation : run <nom>@<version exacte>",
        b"syntax error" => b"erreur de syntaxe",
        b"unterminated quote" => "guillemet fermant manquant".as_bytes(),
        b"too many words, stages, redirections or characters" => {
            "trop de mots, d’étapes, de redirections ou de caractères".as_bytes()
        },
        b"bad substitution" => b"substitution invalide",
        b"word too long" => b"mot trop long",
        b"value too long" => b"valeur trop longue",
        b"file name too long" => b"nom de fichier trop long",
        b"empty file name" => b"nom de fichier vide",
        b"cannot set the variable (name or value too long, or too many variables)" => {
            "impossible de définir la variable (nom ou valeur trop longs, ou trop de variables)"
                .as_bytes()
        },
        b"a builtin cannot be redirected" => {
            "impossible de rediriger une commande intégrée".as_bytes()
        },
        b"a builtin cannot be piped" => {
            "impossible de placer une commande intégrée dans un tube".as_bytes()
        },
        b"a command is missing before the redirection" => {
            b"commande manquante avant la redirection"
        },
        b"command not found" => b"commande introuvable",
        b"cannot run" => "impossible d’exécuter la commande".as_bytes(),
        b"too many redirections" => b"trop de redirections",
        b"cannot open" => "impossible d’ouvrir".as_bytes(),
        b"cannot create a pipe" => "impossible de créer un tube".as_bytes(),
        b"cannot start (too many processes or out of memory)" => {
            "démarrage impossible (trop de processus ou mémoire insuffisante)".as_bytes()
        },

        // Argument parsing and base utility diagnostics.
        b"cannot read the arguments\n" => b"impossible de lire les arguments\n",
        b"arguments too long\n" => b"arguments trop longs\n",
        b"damaged arguments\n" => "arguments endommagés\n".as_bytes(),
        b"line too long" => b"ligne trop longue",
        b"too many files" => b"trop de fichiers",
        b"too many files (4 at most)" => b"trop de fichiers (4 au maximum)",
        b"too many files (8 at most)" => b"trop de fichiers (8 au maximum)",
        b"too many names (8 at most)" => b"trop de noms (8 au maximum)",
        b"too many sources (8 at most)" => b"trop de sources (8 au maximum)",
        b"too many lines (2048 at most)" => b"trop de lignes (2048 au maximum)",
        b"too many operands" => "trop d’opérandes".as_bytes(),
        b"has no file name" => b"nom de fichier manquant",
        b"target path too long" => b"chemin de destination trop long",
        b"input too large (65536 bytes at most)" => {
            "entrée trop volumineuse (65536 octets au maximum)".as_bytes()
        },
        b"same file as the source, nothing done" => {
            "la source et la destination désignent le même fichier".as_bytes()
        },
        b"is a directory (mv moves files only)" => "mv ne déplace que des fichiers".as_bytes(),
        b"copied, but could not be removed:" => {
            "copie effectuée, suppression impossible".as_bytes()
        },
        b"one input only" => "une seule entrée autorisée".as_bytes(),
        b"-d and -u exclude each other" => b"-d et -u sont incompatibles",
        b"-d and -s go with -f" => "les options -d et -s nécessitent -f".as_bytes(),
        b"-n needs a number" => "l’option -n attend un nombre".as_bytes(),
        b"bad line count (a plain decimal number)" => {
            "nombre de lignes invalide (nombre décimal attendu)".as_bytes()
        },
        b"at most 256 lines can be kept (-n 256)" => b"256 lignes au maximum (-n 256)",
        b"the last lines do not fit in 16384 bytes" => {
            "les dernières lignes dépassent 16384 octets".as_bytes()
        },
        b"too long (3600 seconds at most)" => {
            "durée trop longue (3600 secondes au maximum)".as_bytes()
        },
        b"empty set" => b"ensemble vide",
        b"a range goes backwards" => "intervalle indiqué dans le mauvais ordre".as_bytes(),
        b"a set is too long (256 bytes at most once expanded)" => {
            "ensemble trop long (256 octets au maximum après expansion)".as_bytes()
        },
        b"missing SET2 (translation needs two sets)" => {
            "SET2 manquant (le remplacement nécessite deux ensembles)".as_bytes()
        },
        b"extra SET2 (-d takes one set; with -s the second is squeezed)" => {
            "SET2 superflu (l’option -d attend un seul ensemble)".as_bytes()
        },
        b"bad escape (\\n \\t \\r \\\\ \\- \\NNN octal up to \\377)" => {
            "échappement invalide (\\n \\t \\r \\\\ \\- \\NNN en octal, jusqu’à \\377)".as_bytes()
        },
        b"empty list" => b"liste vide",
        b"bad list (positions like 1,3-5,7-)" => {
            "liste invalide (positions du type 1,3-5,7-)".as_bytes()
        },
        b"positions start at 1" => "les positions commencent à 1".as_bytes(),
        b"too many items in the list (16 at most)" => {
            "liste trop longue (16 éléments au maximum)".as_bytes()
        },
        b"only one of -b, -c, -f" => b"choisissez une seule option parmi -b, -c et -f",
        b"the delimiter is a single byte" => "le séparateur doit tenir sur un octet".as_bytes(),
        b"an option is missing its value" => b"une option attend une valeur",
        b"give one of -b, -c, -f (cut -f LIST [-d C] [files...])" => {
            "indiquez -b, -c ou -f (cut -f LISTE [-d C] [fichiers...])".as_bytes()
        },
        b"unknown option (cp source target | cp source... directory)" => {
            b"option inconnue (cp source cible | cp source... dossier)"
        },
        b"unknown option (cut -b|-c|-f LIST [-d C] [-s] [files...])" => {
            b"option inconnue (cut -b|-c|-f LISTE [-d C] [-s] [fichiers...])"
        },
        b"unknown option (grep [-v] [-c] [--] pattern [files...])" => {
            b"option inconnue (grep [-v] [-c] [--] motif [fichiers...])"
        },
        b"unknown option (head [-n N] [files...])" => {
            b"option inconnue (head [-n N] [fichiers...])"
        },
        b"unknown option (mkdir [-p] directories...)" => {
            b"option inconnue (mkdir [-p] dossiers...)"
        },
        b"unknown option (mv source target | mv source... directory)" => {
            b"option inconnue (mv source cible | mv source... dossier)"
        },
        b"unknown option (rm [-f] [-d] files...)" => b"option inconnue (rm [-f] [-d] fichiers...)",
        b"unknown option (sort [-r] [-n] [-u] [files...])" => {
            b"option inconnue (sort [-r] [-n] [-u] [fichiers...])"
        },
        b"unknown option (tail [-n N] [files...])" => {
            b"option inconnue (tail [-n N] [fichiers...])"
        },
        b"unknown option (tee [-a] [files...])" => b"option inconnue (tee [-a] [fichiers...])",
        b"unknown option (tr [-d] [-s] SET1 [SET2])" => {
            b"option inconnue (tr [-d] [-s] SET1 [SET2])"
        },
        b"unknown option (uniq [-c] [-d] [-u] [file])" => {
            b"option inconnue (uniq [-c] [-d] [-u] [fichier])"
        },
        b"usage: cp source target | cp source... directory" => {
            b"utilisation : cp source cible | cp source... dossier"
        },
        b"usage: grep [-v] [-c] pattern [files...]" => {
            b"utilisation : grep [-v] [-c] motif [fichiers...]"
        },
        b"usage: ls [directory]" => b"utilisation : ls [dossier]",
        b"usage: mkdir [-p] directories..." => b"utilisation : mkdir [-p] dossiers...",
        b"usage: mv source target | mv source... directory" => {
            b"utilisation : mv source cible | mv source... dossier"
        },
        b"usage: rm [-f] [-d] files..." => b"utilisation : rm [-f] [-d] fichiers...",
        b"usage: sleep seconds (0 to 3600)" => {
            "utilisation : sleep secondes (de 0 à 3600)".as_bytes()
        },
        b"usage: tr [-d] [-s] SET1 [SET2]" => b"utilisation : tr [-d] [-s] SET1 [SET2]",
        // Human-readable benchmark errors. Their JSON records never use this function.
        b"usage: bench_mem write|read [ticks]" => b"utilisation : bench_mem write|read [ticks]",
        b"brk failed" => "échec de brk".as_bytes(),
        b"usage: bench_yield alone|pair [ticks]  (pair: bench_yield peer | bench_yield pair)" => {
            b"utilisation : bench_yield alone|pair [ticks] (mode pair : bench_yield peer | bench_yield pair)"
        },
        b"the writer is missing (use: bench_pipe writer | bench_pipe reader)" => {
            "processus d’écriture manquant (bench_pipe writer | bench_pipe reader)".as_bytes()
        },
        b"usage: bench_pipe self [ticks] | bench_pipe writer | bench_pipe reader [ticks]" => {
            b"utilisation : bench_pipe self [ticks] | bench_pipe writer | bench_pipe reader [ticks]"
        },
        b"short or failed write (stdout must be a fresh file: bench_file write > f)" => {
            "écriture incomplète ou échouée (dirigez la sortie vers un fichier neuf : bench_file write > f)".as_bytes()
        },
        b"read failed (stdin must be the file: bench_file read < f)" => {
            "lecture échouée (donnez le fichier en entrée : bench_file read < f)".as_bytes()
        },
        b"the file must hold exactly 1 MiB" => b"le fichier doit contenir exactement 1 Mio",
        b"usage: bench_file write > /tmp/f  |  bench_file read < /tmp/f" => {
            b"utilisation : bench_file write > /tmp/f | bench_file read < /tmp/f"
        },
    };
    for &(key, translation) in MESSAGES {
        if original == key { return translation; }
    }
    original
}
