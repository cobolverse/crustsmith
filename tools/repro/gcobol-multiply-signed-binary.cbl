      *> gcobol 16 (r16-8246): MULTIPLY A BY B with A a signed binary item
      *> stops the compiler, at every optimization level:
      *>   internal compiler error: Attempting an assignment of differing
      *>   types (fast_multiply, genmath.cc:817)
      *> Unsigned A compiles; so does COMPUTE B = A * B. GnuCOBOL prints
      *> +00012. Found by crustsmith-diff --levels.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. MULTSB.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 A PIC S9(4) COMP-5 VALUE 3.
       01 B PIC S9(4) COMP-5 VALUE 4.
       PROCEDURE DIVISION.
           MULTIPLY A BY B
           DISPLAY B
           STOP RUN.
