CREATE CONSTRAINT IF NOT EXISTS FOR (n:Account) REQUIRE n.id IS UNIQUE;
CREATE (:Account {id: 'linked'})-[:SHARES_DEVICE]->(:Compromised {id: 'bad_node'});
