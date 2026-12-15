      *> gcobol 15.2: SIGSEGV. The COMPUTE ... ON SIZE ERROR in P2 crashes
      *> because the one earlier in the source (P1) has never run. Running
      *> P1's first, or making either an ADD, avoids it. GnuCOBOL prints
      *> K=007. Found by crustsmith-diff.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. SEORDER.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 B PIC 9(3) VALUE 7.
       01 K PIC 9(3) VALUE 0.
       PROCEDURE DIVISION.
           PERFORM P2.
           STOP RUN.
       P1.
           COMPUTE B = B
               ON SIZE ERROR DISPLAY "SIZE ERROR"
           END-COMPUTE.
       P2.
           COMPUTE K = B
               ON SIZE ERROR DISPLAY "SIZE ERROR"
           END-COMPUTE
           DISPLAY "K=" K.
