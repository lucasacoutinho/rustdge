FROM php:8.3-cli-alpine

RUN apk add --no-cache git linux-headers protobuf unzip ${PHPIZE_DEPS} \
    && docker-php-ext-install sockets \
    && pecl install msgpack \
    && docker-php-ext-enable msgpack

COPY --from=composer:2 /usr/bin/composer /usr/bin/composer

WORKDIR /app

COPY php/composer.json php/composer.lock ./
RUN mkdir -p generated
RUN composer install --no-interaction --no-progress --prefer-dist --optimize-autoloader

COPY proto /proto
RUN protoc --php_out=generated --proto_path=/proto /proto/greeter.proto

COPY php/ ./
RUN composer dump-autoload --optimize

CMD ["composer", "test"]
