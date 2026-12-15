      *> gcobol 15.2: wrong result. Subtracting a product that has a
      *> compound factor yields 0 or 1, and misses ON SIZE ERROR.
      *> GnuCOBOL prints K=+00007, +00005, +00003 and L=+00046.
      *> gcobol prints K=+00000, +00001, +00001 and L=+00005.
      *> B - C * A and (H + Z) * D + J are right. Found by crustsmith-diff.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. PRODSUB.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 A PIC 9 VALUE 1.
       01 B PIC 9(3) VALUE 7.
       01 C PIC 9 VALUE 0.
       01 H PIC 9(3) VALUE 2.
       01 Z PIC 99 VALUE 3.
       01 D PIC 9(5) VALUE 10.
       01 J PIC 9(6) VALUE 4.
       01 K PIC S9(5) VALUE 0.
       01 L PIC S9(5) VALUE 0.
       PROCEDURE DIVISION.
           PERFORM 3 TIMES
               COMPUTE K = B - 2 * C * A
               DISPLAY "K=" K
               ADD 1 TO C
           END-PERFORM
           COMPUTE L = (H + Z) * D - J
           DISPLAY "L=" L
           STOP RUN.
