CREATE CONSTRAINT IF NOT EXISTS FOR (n:Account) REQUIRE n.id IS UNIQUE;
CREATE (a:Account {id: 'linked'}), (d:Device {id: 'shared-tablet'}),
       (b:Account:RestrictedAccount {id: 'bad-1'}), (c:Account:RestrictedAccount {id: 'bad-2'}),
       (a)-[:SHARES_DEVICE]->(d), (d)-[:SHARES_DEVICE]->(b), (d)-[:SHARES_DEVICE]->(c);
