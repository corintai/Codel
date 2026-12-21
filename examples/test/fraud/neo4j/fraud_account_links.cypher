CREATE CONSTRAINT IF NOT EXISTS FOR (n:Account) REQUIRE n.id IS UNIQUE;
CREATE (a:Account {id: 'a9'}), (d:Device {id: 'shared'}),
       (b:Account:ConfirmedFraud {id: 'bad-1'}), (c:Account:ConfirmedFraud {id: 'bad-2'}),
       (a)-[:SHARES_DEVICE]->(d), (d)-[:SHARES_DEVICE]->(b), (d)-[:SHARES_DEVICE]->(c);
