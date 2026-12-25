CREATE TABLE attempts(region TEXT, uid TEXT, occurred BIGINT NOT NULL, status TEXT, amount BIGINT, price DOUBLE PRECISION, fixed_price REAL);
INSERT INTO attempts VALUES
('a','x',59,'failed',99,99,99), ('a','x',60,'failed',1,1.25,1.25), ('a','x',119,'failed',5,2.75,2.75),
('a','x',70,'failed',5,2.75,2.75), ('a','x',75,'failed',NULL,NULL,NULL),
('a','x',120,'failed',99,99,99), ('a','x',121,'failed',99,99,99), ('a','x',61,'FAILED',99,99,99),
('a','x',61,NULL,99,99,99), ('a','x',61,'success',99,99,99), ('b','x',61,'failed',99,99,99),
('a','y',61,'failed',99,4,4.000), ('a','decimal',61,'failed',NULL,12.34,12.34),
('a','large',80,'failed',4503599627370496,NULL,NULL), ('a','large',81,'failed',4503599627370497,NULL,NULL),
('a','reverse',80,'failed',4503599627370497,NULL,NULL), ('a','reverse',81,'failed',4503599627370496,NULL,NULL),
('a','missing',80,'failed',NULL,NULL,NULL),
('a','cancel',80,'failed',NULL,1e16,10000000000000000.0), ('a','cancel',81,'failed',NULL,1,1), ('a','cancel',82,'failed',NULL,-1e16,-10000000000000000.0),
('a','permuted',80,'failed',NULL,1e16,10000000000000000.0), ('a','permuted',81,'failed',NULL,-1e16,-10000000000000000.0), ('a','permuted',82,'failed',NULL,1,1),
('max','x',80,'failed',9007199254740991,NULL,NULL),
('min','x',80,'failed',-9007199254740991,NULL,NULL),
('overflow','x',80,'failed',9007199254740992,NULL,NULL),
('adjacent','x',80,'failed',9007199254740993,NULL,NULL),
('underflow','x',80,'failed',-9007199254740992,NULL,NULL),
('hidden','other',121,'failed',9007199254740992,NULL,NULL),
('absent','x',80,'failed',NULL,NULL,NULL);
