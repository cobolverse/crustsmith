      *> gcobol 15.2: DIVIDE ... GIVING ... REMAINDER with a negative
      *> dividend takes ON SIZE ERROR and leaves the remainder 0, even
      *> with signed receivers. GnuCOBOL prints SQ=-00002 SR=-00288.
      *> Found by crustsmith-diff.
       IDENTIFICATION DIVISION.
       PROGRAM-ID. REMNEG.
       DATA DIVISION.
       WORKING-STORAGE SECTION.
       01 Y PIC S9(4) VALUE -1296.
       01 SQ PIC S9(5) VALUE 0.
       01 SR PIC S9(5) VALUE 0.
       PROCEDURE DIVISION.
           DIVIDE Y BY 504 GIVING SQ REMAINDER SR
               ON SIZE ERROR DISPLAY "SIZE ERROR"
           END-DIVIDE
           DISPLAY "SQ=" SQ " SR=" SR
           STOP RUN.
