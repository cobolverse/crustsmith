      *> gcobol 15.2 rejects "IF X IS NOT HEXDIGIT" (a class condition with
      *> IS NOT; "X NOT HEXDIGIT" compiles). GnuCOBOL prints NOT HEX.
      *> Found by crustsmith-diff.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. CLS.
       ENVIRONMENT DIVISION.
       CONFIGURATION SECTION.
       SPECIAL-NAMES.
           CLASS HEXDIGIT IS "0" THRU "9" "A" THRU "F".
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 X PIC X(4) VALUE "12G4".
       PROCEDURE DIVISION.
            IF X IS HEXDIGIT
                DISPLAY "HEX"
            END-IF
            IF X IS NOT HEXDIGIT
                DISPLAY "NOT HEX"
            END-IF
            STOP RUN.
