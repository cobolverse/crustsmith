      *> cobol2rust v0.3.0: STRING space-fills the rest of the receiver.
      *> STRING leaves the positions after the last character it writes
      *> unchanged, so GnuCOBOL and gcobol print ITEM  FIELD0.
      *> cobol2rust prints ITEM  FIELD. Found by crustsmith-diff.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. STRPAD.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 R PIC X(12) VALUE ZEROS.
       01 A PIC X(6) VALUE "ITEM".
       PROCEDURE DIVISION.
           STRING A DELIMITED BY SIZE
                  "FIELD" DELIMITED BY SIZE
                  INTO R
           END-STRING
           DISPLAY R
           STOP RUN.
