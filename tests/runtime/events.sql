CREATE TABLE attempts(region TEXT, uid TEXT, occurred BIGINT NOT NULL, status TEXT, amount BIGINT);
INSERT INTO attempts VALUES
('a','x',59,'failed',99), ('a','x',60,'failed',1), ('a','x',119,'failed',5),
('a','x',70,'failed',5), ('a','x',75,'failed',NULL),
('a','x',120,'failed',99), ('a','x',121,'failed',99), ('a','x',61,'FAILED',99),
('a','x',61,NULL,99), ('a','x',61,'success',99), ('b','x',61,'failed',99),
('a','y',61,'failed',99),
('a','large',80,'failed',4503599627370496), ('a','large',81,'failed',4503599627370497),
('a','reverse',80,'failed',4503599627370497), ('a','reverse',81,'failed',4503599627370496),
('a','missing',80,'failed',NULL);
