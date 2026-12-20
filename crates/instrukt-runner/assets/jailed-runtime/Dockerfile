FROM node:22-slim

WORKDIR /app
COPY package.json /app/package.json
RUN npm install --omit=dev --no-audit --no-fund && npm cache clean --force
COPY jailed-pi-entry.mjs /app/jailed-pi-entry.mjs

RUN useradd --create-home --shell /usr/sbin/nologin jailed \
    && chown -R jailed:jailed /app

USER jailed
ENV NODE_ENV=production HOME=/tmp
ENTRYPOINT ["node", "-e", "setInterval(() => {}, 1 << 30)"]
