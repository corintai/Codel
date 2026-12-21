CREATE CONSTRAINT IF NOT EXISTS FOR (n:Author) REQUIRE n.id IS UNIQUE;
CREATE (:Author {id: 'author_42'})-[:SHARES_DEVICE]->(:BlockedAccount {id: 'blocked'});
