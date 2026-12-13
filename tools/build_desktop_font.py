"""Generate Ubuntu Sans derivative ivOS from the pinned upstream fonts.

Pillow 12.2.0, FreeType 2.14.1. Sources, licenses and reproduction steps:
docs/ubuntu-sans.md. Inter v4.1 supplies only the missing keymap glyphs.
"""

import argparse
import hashlib
from pathlib import Path
import struct

from PIL import ImageFont

ROOT = Path(__file__).resolve().parents[1]
DESTINATION = ROOT / "kernel/assets/desktop-font"
FONT_SHA256 = "37e90bba45a2a1172d9f6078e45daebaa1b4e537943205cc1309f142a254fe40"
FALLBACK_SHA256 = "4989b125924991b90d05b2d16e0e388c48f7d5bb8b30539bbf9c755278d0ccaf"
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


def atlas(source, fallback, size, weight, characters, output):
    font = ImageFont.truetype(source, size, layout_engine=ImageFont.Layout.BASIC)
    font.set_variation_by_axes([100, weight])  # Ubuntu Sans axes: width, weight
    backup = ImageFont.truetype(fallback, size, layout_engine=ImageFont.Layout.BASIC)
    backup.set_variation_by_axes([14, weight])  # Inter axes: optical size, weight
    missing = bytes(font.getmask("\uffff", mode="L"))
    records = bytearray()
    coverage = bytearray()
    for char in sorted(characters):
        mask, (left, top) = font.getmask2(char, mode="L", anchor="ls")
        face = font
        if bytes(mask) == missing:
            face = backup
            mask, (left, top) = face.getmask2(char, mode="L", anchor="ls")
            if bytes(mask) == bytes(face.getmask("\uffff", mode="L")):
                raise ValueError(f"Missing glyph U+{ord(char):04X}")
        advance = round(face.getlength(char))
        # Crop transparent side bearings, while preserving origin and advance.
        bbox = mask.getbbox()
        if bbox:
            left += bbox[0]
            top += bbox[1]
            mask = mask.crop(bbox)
        width, height = mask.size
        records.extend(RECORD.pack(ord(char), len(coverage), width, height, left, top, advance))
        coverage.extend(pack_coverage(bytes(mask)))
    output.write_bytes(struct.pack("<H", len(characters)) + records + coverage)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("font", type=Path)
    parser.add_argument("--fallback", type=Path, help="InterVariable.ttf beside UbuntuSans.ttf by default")
    args = parser.parse_args()
    fallback = args.fallback or args.font.with_name("InterVariable.ttf")
    if hashlib.sha256(args.font.read_bytes()).hexdigest() != FONT_SHA256:
        parser.error("Expected Ubuntu Sans from google/fonts at 12ce293bf4")
    if hashlib.sha256(fallback.read_bytes()).hexdigest() != FALLBACK_SHA256:
        parser.error("Expected InterVariable.ttf from release v4.1")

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
        "0123456789+ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
        " %./-—−·›():ÉÈÀÇÎÔÙéèêëàâçîïôùûüœ’"
    )
    dashboard += "ÂÄÊËÏÛÜŸŒ"
    heading.update(dashboard)
    # Document titles may contain arbitrary punctuation and Latin-1 characters.
    heading.update(body)
    caption.update(dashboard + "äÿæ…!&")
    caption.update(chr(code) for code in range(0x20, 0x7F))
    body.update("—−·›")
    for scale in (1, 2):
        atlas(args.font, fallback, 64 * scale, 400, set("0123456789:?"), DESTINATION / f"clock-{scale}x.bin")
        atlas(args.font, fallback, 14 * scale, 425, caption, DESTINATION / f"caption-{scale}x.bin")
        atlas(args.font, fallback, 18 * scale, 400, body, DESTINATION / f"body-{scale}x.bin")
        atlas(args.font, fallback, 24 * scale, 525, heading, DESTINATION / f"heading-{scale}x.bin")


if __name__ == "__main__":
    main()
