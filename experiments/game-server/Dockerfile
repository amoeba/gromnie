# `deploy.sh` builds the program beforehand, as the VPS has too little memory for that.
FROM gcr.io/distroless/static-debian12
USER 32767:32767
COPY gromnie-server /gromnie-server
ENTRYPOINT ["/gromnie-server"]
# In memory, as chosen in `setup`.
CMD ["run"]
