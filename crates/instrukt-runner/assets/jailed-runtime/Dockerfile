FROM node:22-slim@sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e

WORKDIR /app
COPY package.json package-lock.json /app/
RUN npm ci --omit=dev --no-audit --no-fund && npm cache clean --force
COPY jailed-pi-entry.mjs /app/jailed-pi-entry.mjs

RUN useradd --create-home --shell /usr/sbin/nologin jailed \
    && chown -R jailed:jailed /app
USER jailed

ENV HOME=/tmp
CMD ["node", "-e", "setInterval(() => {}, 2147483647)"]
