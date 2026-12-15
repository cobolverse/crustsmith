      *> cobol2rust v0.3.0: a COMPUTE whose exact result has 17 integer
      *> digits loses its low digits (the arithmetic is done in f64). The
      *> exact value is 17475422182112799.944. GnuCOBOL and gcobol print
      *> +17475422182112799; cobol2rust prints +17475422182112800.
      *> Found by crustsmith-diff.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. F64C.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 A PIC 9(6) VALUE 188369.
       01 B PIC 9(7)V999 VALUE 9382310.177.
       01 R PIC S9(17) VALUE 0.
       PROCEDURE DIVISION.
           COMPUTE R = 9888 * A * B + 1577
           DISPLAY R
           STOP RUN.
