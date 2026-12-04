"""Generate the desktop's lossless byte-coverage atlases (Pillow 12.2.0).

Pass InterVariable.ttf from Inter v4.1, available at
https://raw.githubusercontent.com/rsms/inter/v4.1/docs/font-files/InterVariable.ttf.
The Open Font License is in kernel/assets/desktop-font/OFL.txt.
"""

import argparse
import hashlib
from pathlib import Path
import struct

from PIL import ImageFont

ROOT = Path(__file__).resolve().parents[1]
DESTINATION = ROOT / "kernel/assets/desktop-font"
FONT_SHA256 = "4989b125924991b90d05b2d16e0e388c48f7d5bb8b30539bbf9c755278d0ccaf"
RECORD = struct.Struct("<HIBBbbB")


def pack_coverage(mask):
    """Keep fractional alpha verbatim. Mark 0 and 255 with an extra run-length byte."""
    result = bytearray()
    start = 0
    while start < len(mask):
        alpha = mask[start]
        result.append(alpha)
        length = 1
        if alpha in (0, 255):
            while length < 256 and start + length < len(mask) and mask[start + length] == alpha:
                length += 1
            result.append(length - 1)
        start += length
    return result


def atlas(source, size, weight, characters, output):
    font = ImageFont.truetype(source, size, layout_engine=ImageFont.Layout.BASIC)
    font.set_variation_by_axes([14, weight])  # Keep Inter's text optical size.
    records = bytearray()
    coverage = bytearray()
    for char in sorted(characters):
        mask, (left, top) = font.getmask2(char, mode="L", anchor="ls")
        width, height = mask.size
        advance = round(font.getlength(char))
        records.extend(RECORD.pack(ord(char), len(coverage), width, height, left, top, advance))
        coverage.extend(pack_coverage(bytes(mask)))
    output.write_bytes(struct.pack("<H", len(characters)) + records + coverage)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("font", type=Path)
    args = parser.parse_args()
    if hashlib.sha256(args.font.read_bytes()).hexdigest() != FONT_SHA256:
        parser.error("InterVariable.ttf from release v4.1 is required")

    keymap = (ROOT / "user/src/keymap.rs").read_text(encoding="utf-8")
    body = {chr(code) for code in (*range(0x20, 0x7F), *range(0xA0, 0x100))}
    body.update(char for char in keymap if 0x100 <= ord(char) <= 0xFFFF and char.isprintable())
    body.update("ÉÈÊËÎÏÔÙÛÜÇÀÂÄŒœŸ…’€")
    heading = set(
        "Ivoire OS Paramètres Settings Typing test Essai de saisie ?"
        "Classeur Files Bac Bin Recherche Search Réglages Bureau Desktop Aperçu Preview"
        "Supprimer définitivement ? Delete permanently?"
        "Créer un compte Create an account Connexion Sign in"
        "Ouverture du bureau Starting desktop Stockage indisponible Storage unavailable"
        "Compte endommagé Account damaged"
    )
    caption = set(
        "Système System Desktop interface Interface du bureau Physical key layout "
        "Disposition des touches F1 F2 Language Langue Keyboard Clavier ?"
        "Classeur Files Bac Bin Recherche Search Réglages Name Nom "
        "Move to bin Mettre au bac Delete permanently Supprimer du bac Restore Restaurer"
        "Entrée pour confirmer, Échap pour annuler. Enter to confirm, Esc to cancel."
        "Username Nom d’utilisateur Password Mot de passe Confirm password Confirmer le mot de passe"
        "Creating account… Création du compte… Checking password… Vérification du mot de passe…"
        "Incorrect password. Mot de passe incorrect. Passwords do not match. Les mots de passe diffèrent."
        "Use A-Z, 0-9, dot, - or _. Utilisez A-Z, 0-9, point, - ou _."
        "Use at least 12 characters. Utilisez au moins 12 caractères."
        "Secure random source unavailable. Source aléatoire sécurisée indisponible."
        "Could not save the account. Impossible d’enregistrer le compte."
        "An account already exists. Un compte existe déjà."
        "Account data is damaged. Les données du compte sont endommagées."
    )
    # Window chrome and measurements use the same glyphs in either locale.
    dashboard = (
        "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
        " %./-—−·›():ÉÈÀÇÎÔÙéèêëàâçîïôùûüœ’"
    )
    heading.update(dashboard)
    caption.update(dashboard)
    body.update("—−·›")
    for scale in (1, 2):
        atlas(args.font, 64 * scale, 450, set("0123456789:?"), DESTINATION / f"clock-{scale}x.bin")
        atlas(args.font, 14 * scale, 400, caption, DESTINATION / f"caption-{scale}x.bin")
        atlas(args.font, 18 * scale, 400, body, DESTINATION / f"body-{scale}x.bin")
        atlas(args.font, 24 * scale, 600, heading, DESTINATION / f"heading-{scale}x.bin")


if __name__ == "__main__":
    main()
