      *> gcobol 15.2: SIGSEGV in DIVIDE ... REMAINDER when the REMAINDER
      *> receiver is a LINKAGE SECTION item. GnuCOBOL prints M=00004.
      *> Found by crustsmith-diff.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. MAINP.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 M PIC 9(5) VALUE ZERO.
       PROCEDURE DIVISION.
            CALL "SUBP" USING M
            DISPLAY "M=" M
            STOP RUN.
       END PROGRAM MAINP.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. SUBP.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 A PIC S9(2) VALUE 84.
       01 Q PIC 9(2).
       LINKAGE SECTION.
       01 LM PIC 9(5).
       PROCEDURE DIVISION USING LM.
            DIVIDE A BY 8 GIVING Q REMAINDER LM.
            GOBACK.
       END PROGRAM SUBP.
