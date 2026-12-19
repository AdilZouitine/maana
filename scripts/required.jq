def accepted:
  type == "object" and
  (keys == ["bench","check","coverage","e2e","mutants","release","security","test"]) and
  all(.[]; .result == "success");
