      *> ferrobol (main, 2026-12-15): four divergences from GnuCOBOL 3.2 and
      *> gcobol 15.2, which agree on every line:
      *>   A: VALUE 549398.711 in PIC 9(6)V999 holds 549398.071
      *>   D: MOVE 1234 TO PIC 9(2) keeps 1234 (should truncate to 34)
      *>   E: a positive signed item displays without its sign (+012)
      *>   T: DISPLAY drops the trailing spaces of PIC X(5) ("AB   |")
      *> GnuCOBOL prints: 549398.711 / 34 / +012 / AB   |
      *> Found by crustsmith-diff.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. FERRO1.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 A PIC 9(6)V999 VALUE 549398.711.
       01 D PIC 9(2) VALUE 0.
       01 E PIC S9(3) VALUE 12.
       01 T PIC X(5) VALUE "AB".
       PROCEDURE DIVISION.
           DISPLAY A
           MOVE 1234 TO D
           DISPLAY D
           DISPLAY E
           DISPLAY T "|"
           STOP RUN.
