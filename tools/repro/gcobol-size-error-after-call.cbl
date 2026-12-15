      *> gcobol 15.2: SIGSEGV. A COMPUTE ... ON SIZE ERROR in the caller
      *> crashes after the called program took an ON SIZE ERROR branch.
      *> GnuCOBOL prints SIZE ERROR IN SUBP / D=005. Found by crustsmith-diff.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. MAINP.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 D PIC 9(3) VALUE 0.
       PROCEDURE DIVISION.
            CALL "SUBP"
            COMPUTE D = 5
                ON SIZE ERROR
                    DISPLAY "SIZE ERROR IN MAIN"
            END-COMPUTE
            DISPLAY "D=" D
            STOP RUN.
       END PROGRAM MAINP.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. SUBP.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 X PIC 9(3) VALUE 999.
       PROCEDURE DIVISION.
            COMPUTE X = X + 1
                ON SIZE ERROR
                    DISPLAY "SIZE ERROR IN SUBP"
            END-COMPUTE
            GOBACK.
       END PROGRAM SUBP.
