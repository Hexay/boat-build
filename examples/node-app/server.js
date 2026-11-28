require("http")
  .createServer((_, res) => res.end("hello from a boat-build box\n"))
  .listen(process.env.PORT || 3000);
