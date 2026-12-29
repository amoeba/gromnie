# `deploy.sh` builds the program beforehand, as the VPS has too little memory for that.
FROM gcr.io/distroless/static-debian12
# The owner of the folder with the keys, see the README.
USER 32767:32767
COPY gromnie-sign-in /gromnie-sign-in
EXPOSE 5000
CMD ["/gromnie-sign-in"]
