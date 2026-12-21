CREATE CONSTRAINT IF NOT EXISTS FOR (n:Borrower) REQUIRE n.id IS UNIQUE;
CREATE (:Borrower {id: 'linked'})-[:GUARANTEED_BY]->(:Defaulted {id: 'guarantor_9'});
