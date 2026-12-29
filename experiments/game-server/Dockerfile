# `deploy.sh` builds the program beforehand, as the VPS has too little memory for that.
FROM gcr.io/distroless/static-debian12
USER 32767:32767
COPY gromnie-server /gromnie-server
ENTRYPOINT ["/gromnie-server"]
CMD ["--host", "0.0.0.0", "--in-memory", "--ticket-server", "server.treestats.net", "--ticket-key", "z1uPSXXN3rOlyHl7UeU-UKPvaDWy-K35UHaq0qnjUBw", "--no-passwords", "--publish-to", "https://ac.treestats.net", "--publish-as", "did:web:ac.treestats.net:servers:server.treestats.net", "--record-key", "/data/record.key"]
